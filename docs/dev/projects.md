# Projects

Rules for projects as records across places (Forgejo #40): `crates/protocol/src/rpc/projects.rs`
(the wire types), `src/control/methods/projects.rs` (`list_projects`, `project_set`), and
what joins agents, checkouts, and the project file to a record.
The project file's reconciler, state, and identity: [project-file.md](project-file.md).

- `crates/base/src/project_identity.rs`: the checkout a folder is in and its repository's id, read
  from `.git`, `commondir`, and `config`, never by running git. A remote naming another
  repository on this host takes that one's id.
- `src/projects/registry.rs`: the records in `projects.json` (lock `projects.lock`),
  `locate` (a folder's project and checkout, cached 30 s, which `list_agents` and
  `list_history` call, and `list_projects` for each open terminal session's own folder,
  never a pane's current one; a folder that is gone, or a process's removed one that `/proc`
  names with " (deleted)", keeps the project it was last located in or a known checkout
  holds, never walking up to a repository holding its parents), the sweep of gone checkouts
  (at once when the folder is present again under any record) and, alone, of `local:` records
  nothing names, and the `Projects` store:
  `Local`, or `Coordinated` once joined (`docs/dev/coordinator-state.md`), where `projects.json`
  is the cache `sync` keeps from the coordinator's, dropping a record it no longer holds that
  has no checkout here, the other workers' checkouts carrying `worker`, and `project_set` and `runs_declared` (which one worker runs a project's file)
  differ. `reconcile.rs`'s `hand_over` moves bindings: the file's worker sends each
  change; a worker that comes to run it, with none, takes them up under its own root;
  one that no longer runs it drops its copy once the coordinator holds them.
  Colours stay `colors.rs`'s, by name.
- `src/projects/branch.rs`: the project file from the default branch: refs read from the
  repository's files, the blob through `git ls-tree` and `cat-file` (bounded, no hooks),
  cached by commit; and the fetch `reconcile.rs`'s `project-fetch` thread runs every
  5 minutes (`VENDETTA_TEST_PROJECT_FETCH_MS`). `file.rs` keeps trust by project id
  (`projects-trust.json`) and one root per project: its main checkout, or a container
  project's clone, whose file is read from its repository here.
- `src/projects/placement.rs`: an agent's `on` (`Selector`), the places a project has a
  checkout on (`Candidate`, built in `reconcile.rs`'s `places_for`: this host, the
  sandbox whose own project it is, and with a coordinator each other worker's
  checkout, `WORKER` or `WORKER/SANDBOX`, started and resumed through it), and `decide`: keep a placement while its
  place is there and the selector still matches, else the default or a random match. The
  binding keeps it (`Declared.place`); launches run in its root, and an agent no place
  matches is `waiting_place`, the owner alerted once.
- Tests: unit, and `tests/projects.py` on an owned worker. The contract is
docs/protocol.md, "Projects". Read with `agents.md` and, for sandboxes, `people.md`.

## Files

- `src/people/sandboxes/places.rs`: a sandbox as a place. Its own worker's records and
  entries, where it is `host`, made the host's: checkouts on its place, a `local:host:` id
  as `local:NAME:`, anything naming another place dropped. The link keeps its records in
  `Snapshot::projects`, read again on its `projects` event, and `registry::merge_place` files
  them: its checkouts on its place, a record new here defaulting to it, what it stops
  reporting forgotten, and a sandbox no longer configured keeping none. Its wrapped entries
  show their record's name (`registry::name_of`).
- `src/projects/placing.rs`: where a project's agent starts. `decide` reads a record and a
  place into a run in a checkout, a clone (on the host into `[sandboxes] checkouts`, or the
  project's own container, named after it), or a refusal, with nothing run: `list_projects`
  offers its places from it (`kind` host or sandbox; a sandbox running another project never), and `Control::call_local` turns a `create_agent` by
  `project_id` or `place` into a launch in the checkout before routing. Clones are jobs; the
  launch is asked again once one is done. A sandbox's clone is always its sandbox's own
  project (`places::own_id`), whatever the clone's own origin says; a project's own
  container, once made, is no place of it: a launch there goes through the sandbox's project.
- `list_sandboxes`' `os` is the provisioner's `describe`, asked once per sandbox; `tags` are
  its SSH host's and its project's (`sandbox project set --tags`), `host`'s `[worker] tags`.

## Behavior to preserve

These rules are the owner's (2026-11-28): change them only when asked.

- A project is a record: one repository, many checkouts, its agents wherever they run.
  A place is `host` (this worker) or a sandbox's name. The worker keeps the
  records until a coordinator does.
- Identity is the origin's normalized URL, else the default branch's upstream remote's.
  A repository with no remote is `local:PLACE:DIGEST`: it stays on its place and is never
  cloned elsewhere. Never a folder's name: two repositories of one name are two projects,
  named apart.
- A sandbox is its own project (owner, 2026-12-04): its clone is `local:SANDBOX:DIGEST`
  (`places::own_id`, by its clone's folder), named after the sandbox, whatever its remote,
  so a checkout here of the same repository is another project. The listing, groups,
  settings, trust (`file::project_key`), schedules, and places key it by that id. The
  sandbox's repository folder here is that project too (`places::own_id_of_repository`). Its
  record keeps the clone's remote (`origin`): it outlives its sandbox, a launch on its place
  makes the sandbox again (#40's relaunch), and it never runs on `host`. Another
  repository cloned inside a sandbox keeps its own id. A sandbox made from a project's
  checkout here ("Run in a Sandbox") takes it over (`registry::take_over`, #161): a record
  that folder leaves with no checkout goes, the sandbox's project taking its name and colour;
  a record with no checkout anywhere whose own container has its own project goes so too
  (`registry::taken_over`, before unused records go, or the name goes with them: #185),
  unless something names it, which is how a coordinator files it,
  and messaging moves the group named so, ended chats too (router `regroup.rs`). A sandbox's own
  project numbered after its sandbox (`home-2`) takes the sandbox's name once no record holds it. A person's Chats sandbox and an
  attached sandbox have none.
- An agent joins by its cwd. A repository's worktrees are checkouts of its one project,
  and each agent's row shows its checkout's folder and branch. A pane's tmux session never names
  its project. A cwd in no repository is in Chats (`chats.md`).
- A launch on a place with no checkout clones the origin there, through the place's git
  proxy or providers in a sandbox, or is refused before anything starts: `local:`, a
  remote that does not answer from there, or a person's sandbox given no git.
- Messaging and the apps key a project's group by its record's id
  (`crates/chat-router` `project_key`), never its name, and rename it with its record;
  Chats is one group by id or name, and another person's shared project stays keyed by
  its name and person. A chat carries its checkout, by which the apps group a project's chats.
- A live agent's chat sits in its record's group: one elsewhere moves there (router
  `regroup.rs`, `Transport::move_chats`). A group keyed by a name, as a terminal session
  named them before records, whose live agents all belong to one record merges into its
  group whole, ended chats too, and goes (the app's `group_removed`); a mixed one moves only
  its live chats, and a sandbox's ended chats there follow its live ones when they all leave
  for one group, which moved chats left with a checkout of the sandbox's repository before
  sandboxes were their own projects. Another person's shared project is keyed by its name: only
  their sandbox's chats move, from another of that person's groups, as its name follows its own
  project; their other shared chats and Chats stay. Discord moves none.
- A launch with no place runs on the project's `default_place`, `host` unless set. When a
  sandbox's clone of a project is first filed (here, or by its worker at the coordinator), a
  default still on that worker's `host` moves to the sandbox: it is a sandbox project now.
  A place the owner sets after stays. A default on a sandbox that stops holding the project
  goes back to `host`.
- The project file is read from the pushed `origin/<default branch>` through git objects,
  fetched periodically, never the working tree: a branch or uncommitted edit changes no
  declared agent. Trust is per project id; a new id waits for the owner.
- A declared agent's `on` selects places by `os`, `tag`, and `place` (all must match).
  Every sandbox reports `os`; owner tags are sandbox settings. A pick among matches is
  random and sticks across restarts until its place is gone or the selector changes. A
  selector no place matches leaves the agent waiting for a place, with one alert.
