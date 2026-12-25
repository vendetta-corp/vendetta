# Chooser start and jump dialog

How the chooser opens, where it starts, project headers, the New agent dialog's Place, and Ctrl+K (`apps/tui/src/ui/switcher.rs`, ranked by `crates/kit/src/switcher.rs`). The rest: [chooser.md](chooser.md).

## Behavior to preserve

The owner's rules: change only when asked; add new ones here.

- The Master is the agent the worker lists `master: true`, never a project name. Its header sorts first, then Chats, then the configured order. Its Enter, rename, and delete act on the Master's panes, never the Chats session; deleting Chats spares the Master. New agent from Chats or with nothing selected sends neither project nor folder, so the worker starts a chat. See [chats.md](chats.md).
- The default `sort = "steady"` (`apps/tui/src/ui/order.rs`) shows the worker's `list_order` as given: its projects after the Master and Chats, then pinned ones it lacks by pin, then the rest by name; in a project its vendetta.toml row, its schedules, then its agents in the list's order, a tab's panes in tmux order. What it lacks goes by its group. A pin shows at once, then the list read after its answer. Under activity, name, or status the projects view lists live agents most recently active first, other tabs, then archives newest first.
- Show at once (under 150 ms): draw before any reply from `chooser-snapshot.json` (beside `chooser.json`, same tmux server, saved after navigating), then panes and agents as they arrive (read in parallel), then history; schedules separately. Say the tree is empty only once panes are read. The overview asks for its home page as soon as contributions name it.
- Opened from an agent's pane, select that agent's row, unfolding its project.
- Ctrl+K ranks as the web does, through the kit: with nothing typed, the ones visited on this device last first (`switcher_visits` in `chooser.json`: the agent opened from and the one navigated to; a project only when chosen itself or a pane without an agent), the one shown now second, then by activity; with a query, names holding it first, most recently used first.
- Every sandbox project from `list_sandboxes` is a project row (with or without agents) in both views and search, with its badge and state when not running. Enter on one with no host pane opens New agent in it.
- Project headers are records ([projects.md](projects.md)): a pane is listed under its agent's record, else the record whose checkout here holds its folder, else its session's name; a tmux session never names the project. An agent in no repository is in Chats, whatever session shows it. All of a project's rows sit beneath it whatever checkout or worktree they run in, no row per checkout. The header opens the session named like the project, else the one it shows from. The wire's agent and history entries lack `project_id` and `checkout`: read them from `list_projects` (beside `list_agents`, kept in the snapshot; `Teams::read_projects`).
- **Y** on a record's header edits name, colour, and default place via `project_set`, sending only what changed. **R** and **x** on a header act on the session it opens.

### New agent: Place, Login, Folder

`apps/tui/src/launch_ui/`. The kit's form (`crates/kit/src/new_agent.rs`), which web and iOS ask too, decides what the dialog offers, preselects, refuses, and sends; only its layout, keys, and Folder are the chooser's.

- Places, their words and order, and a run's name are the kit's (`LaunchProject::views`, `KitNewAgent::run`); so are the default places in **Y** (`can_be_default`). A place that starts nothing is muted, its reason beneath the fields.
- Place shows for the record named as Project, else the one whose checkout here holds the folder, never Chats: `default_place` first. A refused place never reaches confirmation.
- A place launches by `project_id`, `place`, and `subdir`. `host` with a folder outside every checkout here launches by folder, unless the record has no checkout here and the untyped folder is not here (another worker's): then by `project_id`, cloning first. A launch whose place is made first (a clone, a run) follows the job (`create_after_job`) in the kit's words (`start_view`); Esc closes the dialog and the launch continues while the chooser is open, opening nothing.
- A failed launch offers Enter to retry only when it started nothing: a refusal, or a place not made. A run's retry names the run the worker answered, through the same maker, so it joins that one and never makes a second. One that may have started offers none.
- A launch by folder sends `place: host`: here, though a sandbox has the project's name. On `host`, an untyped folder outside the checkout here (a sandbox pane's) gives way to that checkout.
- A focused field keeps the focus as rows come and go.
- The open dialog follows the lists (`relist`): what is no longer listed stays, says why, and starts nothing; a review whose start changed returns to the form.
- Denied choices stay listed, grayed with the reason, and refuse at review. Opening, changing place or project, and rereading options move a denied pick to the allowed default.
- A Folder pre-filled from another checkout of the record (a worktree) becomes the host place's `checkout` at the same subfolder; a manager's stays where its first member runs. One the owner types inside such a worktree launches by folder, never `project_id` (which would take the main checkout).

## Validation

Integration tests here run at Deploy, not in the gate; run one by hand when you change it.

tmux fixtures give each project its own `git init` folder and start other sessions outside every repository: a session in this checkout would join its record. `tests/tmux_jump.py` covers the snapshot (`VENDETTA_TEST_CHOOSER_READ_MS` holds back the first read), the selected row, and Ctrl+K. `VENDETTA_TEST_CHOOSER_AGENTS_MS` holds back each agents listing, as a loaded host answers (`tests/tmux_teams.py`).
