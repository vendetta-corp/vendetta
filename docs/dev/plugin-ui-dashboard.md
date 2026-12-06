# Plugin UI: the dashboard

The Overview, `plugins/dashboard`, as a [plugin page](plugin-ui.md).

`plugins/dashboard` subscribes to `agents`, `project_files`, and `tasks`, reads
`overview` and `teams` (at most every 300 ms, and each minute), and publishes page
`overview` and the `nav` contribution `overview` (`label: "Overview"`, `icon: grid`,
`home`, `modes: [advanced]`, `badge`: agents needing you). Nodes:

| Key | Node |
|---|---|
| `top` | `stack`: `head`, `filters`, `notices`, `lanes`, `strip` |
| `head` | `header` "Overview", subtitle the verdict ("2 agents need you · 3 working", "all quiet"), search, trailing `new` |
| `new` | `button` "New agent", `plus`, primary, wide, `{navigate: {new_agent: {}}}` |
| `notices` | `list` of `notice:worker` ("Restart the worker", alarm, no `on`, while `overview` has `replaced_binary`), `notice:schedule:ID` (failed, uncertain, or recovery run → the schedule) and `notice:file:FOLDER` (a project file waiting → the project) |
| `filters` | `filter_bar`: `level` (toggle "All agents" / "Top level", value `top`; first), `project` (chips: Chats first, then those needing you, then by name), `provider` (menu), `team` (menu: managers with a card, by title; values conversation keys) |
| `lanes` | `lanes` of `lane:needs` (Needs you, `ask`, footer `coming`), `lane:working`, `lane:ready`, `lane:ended` (Ended today, tab Ended without a count), split by `vendetta_protocol::overview::lanes` (each conversation once, in its first lane), which messaging's status Live Activity counts too; `open` needs when it has a card, else working |
| `agent:KEY` | `agent` per conversation (its key, else its id), once, in its live lane; facets `project`, `provider`, `team` (every manager above it, any depth); search: title, detail, project, provider; `answers` in Needs you; a manager's `actions` Show team `{filter: {team: [KEY]}}`; `level: [top]` when it has no manager with a card or needs you; a manager's `team` its direct members' `team:HASH` nodes |
| `team:HASH` | `agent` for MEMBER in MANAGER's tree, its key 16 hex digits of FNV-1a over both conversation keys (node keys are at most 200 bytes) (`only: {level: [top]}`, so trees show in Top level alone), the same facets, search, and answers as its card, and its own `team` when it manages one; a member with no live or ended card is left out |
| `coming` | `list` "Coming up", narrow: `run:ID` and `task:ID` rows with `run`/`due` times |
| `strip` | `stack` row, `strip`, wide: `strip:next` (Next: three runs), `strip:today` (Today: count, overdue, two tasks), `strip:resources` while the resources plugin runs, `usage` |
| `strip:resources` | `row` "Hosts": each host's name and "CPU 34% · RAM 61% · Disk 84%" (or its state), toned `ask` with a warning, `on {navigate: {plugin_page: {plugin: "resources", page: "resources"}}}`; read from the `resources` service's `summary` at most every 10 s (`resources.rs`) |
| `notice:resources:HOST:KIND` | each host's warning, first among `notices`, opening Resources |

A key longer than the worker's 200 bytes (sandboxes' conversation keys are long, a team key holds two) is `PREFIX#` and a 16-digit FNV-1a hash of its name, as `team#…`: the worker refuses a page with a longer key, and the plugin would exit on every rebuild.

Top level shows, in each lane, the agents with no manager and those needing you; a
top-level manager's card opens its team as a tree, sub-managers' teams within. A manager
idle while its tree works has state `team_working` and sits in Working.
