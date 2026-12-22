# Plugin UI: the dashboard

`plugins/dashboard/src/page.rs`: page `overview`, subpage `projects`, and
`nav` `overview` (`home`, advanced mode, `badge` agents needing you). Subscribes to `agents`,
`project_files`, `tasks`, `projects`, `pins`, `ui_calls`; reads `overview`, `teams`, `list_projects`,
`pins` (>=300ms, 1m poll).

- **Lanes**: split by `vendetta_protocol::overview::lanes` and sorted by
  `vendetta_protocol::overview::json_order_key` (newest reply first, tie-break activity).
- **Keys**: `agent:KEY` (`PREFIX#` + 16-hex FNV-1a hash when >200B); `team:HASH` hashes manager+member.
- **Show muted** (`muted`, option `show`, default off): muted agents set
  `only: {muted: [show]}`, hidden per device until it is toggled.
- **Put away** (`away`, option `show`, style `line`): only messaging knows what is snoozed or
  settled, so it decides (`plugins/app/src/app_server/put_away.rs`): those cards get
  `only: {away: [show]}`, and `away:line`, the counts and the orders follow, shown or not. The
  dashboard marks what to count (`lane`, `awake`, `badge_chats`). A muted chat is Show muted's
  alone; a manager put away leaves while its team works, as in By state. The chooser shows all.
- **Teams**: idle working-tree manager shows `team_working` in Working; Show team filters
  `{filter: {team: [KEY]}}` (`team` facet lists ancestors).
- **Projects page** (`projects`, from header/strip/coming): lists `list_projects`, `pins`, lane
  counts, `vendetta.toml` notices; actions: `New agent here`, `Pin/Unpin` (`pin_project` -> `set_pin`), `Open`.
- **Strip**: one thing a part, then `+N`.
- `notice:worker`: shown when `replaced_binary` is set. Resources: `strip:resources`, `Hosts`,
  `notice:resources:HOST:KIND` (>=10s summary).
