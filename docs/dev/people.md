# People, sharing, machines, and providers

Rules for people under the admin's account (`src/people/person.rs`, `src/people/instances/`), sharing (`src/people/peers/`), what the admin gives people (`src/people/capabilities.rs`, `src/people/shared_services.rs`), container machines (`src/people/machines/`), and providers (`src/people/connections.rs`, `plugins/github`).

## Files

- `src/people/connections.rs`: providers (docs/protocol.md, "Providers"): what plugins declare (`set_providers`: a `git_host`, `inherit`), the git plumbing for `git_host` providers, what the admin gives a person published as the worker's own `connections` UI, people's summaries for the admin (read from their `connections` pages), and `vendetta providers` over `ui_call`. What the apps show of a provider is plugin UI (docs/dev/plugin-ui.md); they name none.
- `plugins/github`: the `vendetta-github` plugin, the first provider: each person's own GitHub by device flow (`api.rs`), the token in their state (`github/account.json`, 0600), its Connections page, their repositories as a `new_project` source, and their GitHub's git (`host`, github.com by default) from their token on their own sockets through `crates/git-proxy` (its `git` and `listen` modules), as the git proxy serves the admin's git login.
- `src/people/peers/`: people and shares on this computer: `notes.rs` (notes between the people of a shared chat), `identity.rs`
  (who is who: the admin's registry, a person's `[person]`), `shares.rs`
  (`shares.json`), `serve.rs` (a socket per caller, `links/SERVER/CALLER.sock`, answering
  only what is shared, by role), `link.rs` (links to other people's workers and their snapshots), `route.rs`
  (shared entries merged into listings, calls forwarded, `people` and share methods),
  and `cli.rs` (`vendetta share`).
- `src/people/remote.rs`: what `peers/route.rs` and `machines/route.rs` share: handles, wrapping
  answers (keys wrapped, unwrappable ones dropped, paths removed), bounded call times, and
  merging listings and the overview. Who may call what stays in each route.
- `src/people/shared_services.rs`: services for people: the admin's worker serves the service methods
  its plugins declare for people (`people`) over the instance link to people who take them,
  bounding each person's calls by the declaration and calling on their behalf
  (`services::call_as_worker`); a person's worker routes its plugins' calls there for what its
  own plugins do not serve, and fills in what they leave for a method that says `fill`
  (`route`). It names no service: the speech plugin declares voice's methods and bounds.
  `src/people/capabilities.rs`: what the admin has to share now, from the Claude proxy's report and
  the speech service's offer.
- `src/people/person.rs`: a person's Vendetta under the admin's account: `[person]`, `[people]` limits,
  the layout (`people/NAME`, their runtime and link sockets), the host refusals, and `vendetta
  person NAME …`, which the `vendetta-person-{schedule,notify}@NAME` units run.
- `src/people/instances/`: `vendetta instance`, people: checked steps with no root (`system.rs` runs
  `systemctl --user` and `vendetta person`), `instances.json`, and `setup.rs`, their
  folder and config as the admin writes them, with the settings the admin's plugins declare
  for people (`provider_inherits`). `docs/instances.md` is its guide.

## Behavior to preserve

These rules are the owner's: change them only when asked, and add new ones here, not to the root `AGENTS.md`.

- A person is a Vendetta under the admin's account: their workers are the admin's user units
  (`vendetta-person-{schedule,notify}@NAME`) in `people/NAME`, their config the admin's (`[person]`;
  `update` writes its tables again and keeps the rest), and nothing needs root. Their agents run
  only in their container projects, in the admin's rootless Podman as the image's user,
  `vendetta.NAME.PROJECT`, labelled theirs, within `[people]` limits; every host launch, session,
  host project file, and host plugin of theirs is refused (`contained`). Workers link over one
  socket per caller, `links/SERVER/CALLER.sock`: the socket names the caller, never a uid or
  what it says. A machine sees only its own clone, volumes, and target sockets: never a link or
  control socket or another person's. Their Master is an agent in their `master` container
  project, alone there: the worker refuses a second agent in it and sharing it, and the apps
  list it as no project, from `features.master_project`, never a literal name. Each person
  has a Master unless the admin turns theirs off (`--master off`, the People switch, which
  asks first): their config's `[master] project` is then empty and `[master] kept` names
  the project, whose machine is stopped and kept for the admin: not a slot of theirs, listed
  only to the admin, nothing started in it, and its chats sent to no device (their
  conversations stay in the history). Nothing anywhere treats a chat as the Master. Removal plans list each machine and goes only as planned; `--keep-state` exports
  volumes first.
- A link reads again only what the linked worker's event names (agents: the agents, overview,
  and machine targets; history: the history and overview; both with the shares; providers: their
  summaries; shares, people, or a resync: everything), at most every 300 ms, and everything at
  least every 15 s. A prompts event is passed on only when their prompts changed, so two
  linked workers never bounce one.
- A person (instance) has the admin's capabilities through the admin by default: Claude, git,
  services (every service a plugin shares with people, such as transcription and narration), and any added later, each on unless the admin turns it
  off (`instance add/update --claude-login|--git|--services own`, or the People screen's switch per
  person, the same update as a job). The admin's credentials never leave the admin: the person's
  side gets a socket, a link method, or a marker, never a token or key. A person's own setting,
  where they have one, wins. `instance list` and the People screen show each person's. These are
  the worker's own `connections` pages on a person's worker (`origin: "admin"`); the apps draw
  them as any plugin page and name none.
- A provider with `origin: "own"` (GitHub and the like) is per person by design, the opposite of
  what the admin shares: each person connects their own account, its credential stays in their
  folder (0600, in memory, never logged; the admin's own agents could read it, which the owner
  accepts), and never reaches their worker's other callers, the link, the admin's worker, or
  another's container; there is no `instance` flag for it. The admin sees only its status and
  account name. A call is never resent, and the CLI (`vendetta providers`) drives every
  flow, agents included. What the admin shares with people (the Claude proxy's picker) only the
  owner changes: the plugin refuses an agent's `ui_call`.
- Voice for people: the admin's worker transcribes and narrates only for people its registry gives
  voice, named by the socket their link arrives on, within bounds per person (one transcription, 16 MiB, two readings
  idle-closed after two minutes, 4,500-character pieces, 40,000 a reading); only a rewrite preset
  crosses, never a command. The speech plugin declares these bounds (`people`) and keeps those
  of its readings; the core keeps the person checks and the counts it was given, and names no
  service. Neither side keeps or logs audio or text, and nothing is retried.
  A person's voice follows the link: their chat plugins ask again every 10 s and tells
  connected devices with a `features` event, so it comes whichever worker started first and goes
  when the admin stops giving it, with no restart. The speech plugin, which holds the
  credentials, serves the calls.

- A container project's `vendetta.toml` (owner, 2026-11-17): the host reads it only through
  its machine (`read_project_file`), never the clone; trust and starts are the host's, never a
  machine's. Declared machine agents get the host's guards and the machine's (`set_declared`).
  A person's own container projects get them too, trusted by that person; a share never
  trusts or resumes one.

- Notes between people (owner, 2026-11-15): a message in a shared chat that mentions a
  person of it is a note for the chat's people and never reaches the agent, its transcript,
  or its machine. They are the one kind of message Vendetta keeps: the sharer's worker
  holds each chat's (`src/people/peers/notes.rs`, `person-notes/`, 0600, the newest 200, never
  logged) and removes them with the chat; only supervised plugins and a link's person,
  as its socket names them, read or write them. A mention of oneself does nothing.

## Validation

Sharing changes also run `python3 tests/sharing.py`, which has the admin's owned worker and two
people added by `vendetta instance add` (`tests/people.py`) with an owned machine: shares, roles, the sender
line, revocation, a link's raw caller, and the sharer's worker going away.
Chooser changes for sharing also run `python3 tests/tmux_sharing.py`, the chooser on an
owned worker against a scripted sharer on its link socket: the received project's row, a
viewer's and a collaborator's actions, sender labels, and an unreachable sharer.
Instance changes also run `python3 tests/instances.py`, which drives every `vendetta instance`
command with people's real workers under the test's account, against a stand-in `systemctl`
(`tests/stand_in_instances.py`; the units are the test's own XDG_CONFIG_HOME's), failing at
several steps and rerunning, and the settings the admin's GitHub plugin gives people; never
sudo, the owner's units, or the tailnet.
People's machines also run `python3 tests/machines.py --runtime podman --people`: two people
(`test-*`) each with a Master and a machine of the same name, their names, labels, and limits,
neither acting on the other's container, nothing inside reaching another's or any link or
control socket, Claude counted against its own target, and removal, one kept.
Machine changes also run `python3 tests/machines.py`, which has an owned worker on an owned tmux
server link an owned machine (`vendetta-test-*` container, volumes, and image) whose Claude talks
to a synthetic loopback model inside it, and checks launch, the attach pane, messages, images,
screen, focus, stop, resume, deletion, fetch and update, and the boundary; it needs Docker or Podman.
The tests that build a machine image first run `python3 tests/fixtures/machine_build.py`
(`[before] machine`), which builds `vendetta`, `vendetta-host-tmux`, and `vendetta-diff` from the tree
in the Dockerfile's Rust base, so they run on the image's glibc, and puts them in `target/machine/bin`
beside links to the rest of `target/itest`; those tests run that folder's vendetta.
Chooser changes for machines also run `python3 tests/tmux_machines.py`, the chooser in an owned
client against such a machine: the badge, the read-only preview, Enter to the attach pane, stop,
restore and delete from the history, an unreachable and a stopped machine, and refusals' sentences.

Providers layer changes also run `python3 tests/providers.py`, which has an owned worker supervise a
scripted provider plugin: a declaration of a git host alone, its connections and new project
contributions, a call with typed context reaching it, a timeout never resent, one call per node at a
time, the CLI driving a secret flow from stdin and listing a source, and the plugin's end taking its UI. GitHub provider changes also run `python3 tests/github.py`, which has an owned
worker supervise the real plugin against a loopback stand-in GitHub (device flow, API, `git http-backend`):
connect by device code through `vendetta providers`, clone and push github.com through the person's own
token, repositories with a search, a refused token, disconnect, and no token in any log;
`tests/machines.py` pushes to it from inside a machine, and `tests/sharing.py` checks the admin sees a
person's providers' state.

Voice for people, instance capability, or narration changes also run `python3 tests/voice_people.py`,
which has the admin's owned worker and a person added through `tests/people.py`: an admin whose speech plugin has a stand-in transcription command
and a loopback stand-in voice service on a synthetic key, and a person with neither who takes the admin's services
(`--services`). A recording is transcribed and pieces are read through the admin, the person's app device
gets the voice features and a reading, limits refuse, and either side turning voice off gives none.
