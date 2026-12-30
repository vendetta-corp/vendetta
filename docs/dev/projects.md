# Projects

Projects as records across places (`projects::{registry,branch,placement,placing}`, `people::sandboxes::places`, `src/control/methods/projects.rs`). Contract: docs/protocol.md, "Projects". The project file: [project-file.md](project-file.md). Read with `agents.md`, and `people.md` for sandboxes.

## Where things live

- `base::project_identity` never runs git. A repository's URL leaves that repository's own config only through its `split_login`; `without_login` is for free text (git's or a job's output, errors). A plugin's, workflow's, or skill's source is read with `base::source::Source`, whose `text` and `url` have no login: only a fetch, a record, and the config's writer take it (`fetched`, `given`).
- `registry::locate` (cached 30 s) uses a terminal session's own folder, never a pane's current one. A gone folder, or a `/proc` cwd ending " (deleted)", keeps its last project or a known checkout's; never walk up to a parent repository.
- With a coordinator, `projects.json` is the cache `sync` keeps (`docs/dev/coordinator-state.md`); `reconcile.rs`'s `hand_over` moves bindings between the workers that run a project's file.
- `projects::branch` reads the file blob through `git ls-tree`/`cat-file`, bounded, no hooks, cached by commit; fetches every 5 min (`VENDETTA_TEST_PROJECT_FETCH_MS`).

## Behavior to preserve

### What makes one project

- A project is a record: one repository, many checkouts, its agents wherever they run. A place is `host` or a sandbox's name (with a coordinator also `WORKER`, `WORKER/SANDBOX`).
- Identity is the origin's normalized URL, else the default branch's upstream remote's. A remote naming another repository on this host takes that one's id. No remote: `local:PLACE:DIGEST`, never cloned elsewhere. Never a folder's name: two repositories of one name are two projects.
- A sandbox is its own project: its clone is `local:SANDBOX:DIGEST` (`places::own_id`), named after the sandbox, whatever its remote: a checkout here of the same repository is another project. Whatever it lists inside its clone is that one record, the clone first; only the clone gives its origin. Everything (listing, groups, settings, trust, schedules, places) keys it by that id; its repository folder here is that project too. Its record keeps the clone's `origin`, outlives the sandbox (a launch re-makes it), and never runs on `host`. Another repository cloned inside keeps its own id. A person's Chats sandbox and attached sandboxes have none.
- `vendetta sandbox project add --existing DIR` on a checkout takes it over (`registry::take_over`): a record left with no checkout goes, the sandbox's project taking its name and colour, unless something names it. `registry::taken_over` runs before unused records go. Messaging moves that group's chats, ended ones too.
- A sandbox's project numbered after its sandbox (`home-2`) takes the sandbox's name once no record holds it.
- An agent joins by its cwd. Worktrees are checkouts of one project; each row shows its checkout's folder and branch. A tmux session never names a project. A cwd in no repository is in Chats (`chats.md`).

### Starting an agent

- Of a project's clones on one place, the one filed first stays its folder while it is there, wherever agents ran since: a record's `checkouts` keep the order they were filed in.
- A launch on a place with no checkout clones the origin there (the place's git proxy, or providers in a sandbox), or is refused before anything starts: `local:`, an origin unreachable from there, or a person's sandbox given no git. Clones are jobs; the launch is asked again after.
- A sandbox's clone is always its sandbox's own project. A project's own container is no place of it: a launch there goes through the sandbox's project. A sandbox running another project is never offered.
- No place given: the project's `default_place`, `host` unless set. Only `project_set` makes it `pinned`; else the apps' forms start on Auto. Filing a sandbox's clone never moves another project's default. A default on a sandbox that neither holds the project nor is its own reads and runs as `host`, and becomes it at that sandbox's next report.

### Messaging groups

- Messaging and apps key a project's group by record id (`chat-router` `project_key`), never its name, and rename with the record. Chats is one group by id or name. Another person's shared project stays keyed by name and person.
- A live agent's chat sits in its record's group; one elsewhere moves there (router `regroup.rs`). A name-keyed group whose live agents all belong to one record merges whole, ended chats too, and is removed; a mixed one moves only live chats. A sandbox's ended chats follow its live ones when they all leave for one group. For another person's shared project, only their sandbox's chats move. Discord moves none.

### Project file and placement

- The project file is read from the pushed `origin/<default branch>` through git objects, never a branch or the working tree. Trust is per project id; a new id waits for the owner.
- A declared agent's `on` must match in all it names of `os`, `tag`, and `place`. Every sandbox reports `os`; owner tags are sandbox settings. A random pick sticks across restarts until its place is gone or the selector changes. No match leaves it `waiting_place`, alerted once.
