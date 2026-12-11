# Chooser start and jump dialog

How the chooser (`apps/tui`) shows when it opens, where it starts, and Ctrl+K, the jump
dialog (`apps/tui/src/ui/switcher.rs`, ranked by `crates/kit/src/switcher.rs`). The rest
of the chooser: [chooser.md](chooser.md).

## Behavior to preserve

These rules are the owner's: change them only when asked, and add new ones here.

- The Master is the agent the worker lists `master: true`, never a project's name. It
  has its own header, first in every sort (key `master`), then Chats, then the configured
  order. Its header's Enter, rename, and delete act on the Master's panes, never the Chats
  session, and deleting Chats spares the Master. The new-agent dialog started from Chats,
  or with nothing selected, sends neither project nor folder, so the worker starts a chat.
  Chats across surfaces: [chats.md](chats.md).
- The chooser shows at once (owner, 2026-11-22: under 150 ms): it draws before any
  reply, from what the last chooser saw on the same tmux server
  (`chooser-snapshot.json` beside `chooser.json`, saved after it navigates), then
  the panes and the worker's agents as they arrive, read side by side, and the
  history after them; schedules on their own. The tree says nothing is there only
  once the panes are read. Fonts are remembered and checked again beside the first
  reads. The overview asks for its home page as soon as the contributions name it.
- The chooser opened from an agent's pane selects that agent's row, unfolding its
  project. Ctrl+K, the jump dialog (`apps/tui/src/ui/switcher.rs`), ranks as the
  web's does, through the kit's `switcher` (owner, 2026-11-23): agents from the
  history and every project; with nothing typed, the ones visited on this device
  last first (`switcher_visits` in `chooser.json`: the agent opened from, and the
  one navigated to; a project only when it is chosen itself or a pane without an
  agent), the one shown now second, then by activity; with a query, by name and
  when used (owner, 2026-11-25): names holding it first, the last used of them first.
- Every sandbox project the worker's `list_sandboxes` names is a project row, agents
  or none, in both views and in search, with the sandbox badge and its state when it is
  not running. Enter on one with no host pane opens New agent in it, as `n` does: there
  is no session here to open until an agent starts in its sandbox. The launch review
  names the place picked and, when that is a sandbox, the sandbox and its host or this host.

- Project headers are records (owner, 2026-11-28; [projects.md](projects.md)): a pane is
  listed under its agent's record, else the record whose checkout here holds its folder,
  else its session's name; a tmux session never names the project. An agent in no
  repository is in Chats, whatever session shows it (owner, 2026-11-28); a pane with no
  agent outside every checkout stays under its session. The header opens the
  session named like the project, else the one it shows from. A project's rows are
  listed beneath it whatever checkout or worktree each runs in, with no row for a
  checkout, as the apps list them (owner, 2026-12-06).
  `list_projects` is read beside `list_agents` and kept in the snapshot. The wire's agent
  and history entry do not carry `project_id` and `checkout`; the chooser reads them from
  the replies (`Teams::read_projects`).
- The New agent dialog's Place (`apps/tui/src/launch_ui.rs`) shows for the record named as
  the Project, else the one whose checkout here holds the folder, never Chats: the
  project's `default_place` first, every place with its os, tags, and checkout, clone,
  or refusal. A place launches by `project_id`, `place`, and the folder's `subdir` within its
  checkout here; `host` with a folder outside every checkout here launches by folder as
  before, unless it has no checkout here and the folder, not typed, is not here (another
  worker's checkout): then by `project_id`, cloning first. A launch that clones follows the
  job (`create_after_clone`, `crates/protocol/src/rpc/projects.rs`); Esc closes the dialog
  meanwhile, and the launch goes on, opening nothing. A folder launch by a sandbox project's name would start in its sandbox.
  On `host`, a folder the owner did not type that is outside its checkout here (a sandbox's
  pane's) gives way to that checkout. A
  refused place never reaches the confirmation. The Login row (after Provider) and
  placement denials come from `launch_options` per place (`placement_place`: the place
  picked, a sandbox project's `SANDBOX` / `WORKER/SANDBOX`, else `host`); denied choices
  stay listed, grayed ("Claude can't start here: …", "… can't be used here: …"; the row reads
  "None allowed here" when nothing is), and refuse at review; opening, a change of place
  or project, and options read again move a denied harness or login to the allowed default, a harness change takes its default
  login, and a suggested model the login does not run goes back to Default (a typed one
  stays). A refused start shows the worker's message without its code.
- The Folder pre-filled from a selection in another checkout here of its record (a
  worktree an agent runs in) is the host place's `checkout`, the one the worker starts
  in: the main checkout, else the worktree seen last (owner, 2026-12-02), at the same
  folder within it when it has one; a manager's still starts where its first member
  runs. A folder the owner types in such a worktree launches by `cwd` alone, never
  `project_id`, which would take the main checkout.
- **Y** (`EditProject`, `apps/tui/src/project_ui.rs`) on a record's header edits its name,
  colour, and default place through `project_set`, sending only what changed (owner,
  2026-11-28). **R** and **x** on a header still act on the session it opens.

## Validation

Integration tests here run at Deploy, not in the gate; run one by hand when you change it.

The tmux tests give each fixture project its own `git init` folder and start other
sessions outside every repository: a session in this checkout would join its record.
`python3 tests/tmux_jump.py`: the snapshot drawn before the worker's first read
(`VENDETTA_TEST_CHOOSER_READ_MS` holds it back), the agent opened from selected, Ctrl+K's
entries and order, and jumping to an agent and to a project. The kit's ranking has unit
tests in `crates/kit/src/switcher.rs`. Records and checkouts: `headers_are_records_*`
(`ui/tests.rs`); the Place field: `the_place_defaults_*`, `the_login_row_*`, `a_denied_pick_moves_*`, `here_with_no_checkout_*`, `a_launch_waiting_for_its_clone_*`, and the Folder: `a_worktree_folder_*` (`launch_ui/tests.rs`).
