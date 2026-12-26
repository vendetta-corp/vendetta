# Plugin UI: resources

`plugins/resources`: each worker host's CPU, memory, disks, network, agents, and
sandboxes as a [plugin page](plugin-ui.md). Worker side: `src/control/methods/resources.rs`,
`people::sandboxes::stats`, the provisioners' `stats`.

## Sampling

- This host every 2 s from `/proc` and `statvfs` (`/`, `/home`, container storage, once
  per filesystem); network counts physical interfaces only. History: 10 s averages, 15 min.
- Agents every 10 s: this worker's own (`list_agents {local: true}`), measured by their
  `vendetta-agent-*` scope's cgroup; an agent outside a scope is left out.
- Sandboxes: `sandbox_stats` every 10 s, disk every 10 min.
- Fleet: other workers' `snapshot`s via `fleet_resources` every 10 s; an enrolled worker
  that doesn't answer is `unreachable`: its figures are held 10 min, "As of" their time.
- macOS (`macos.rs`): kernel calls only, never a spawned tool; it gives CPU and memory
  for this user's processes only, and an agent is its process tree, not a scope.
- Every read is bounded (files ≤ 256 KiB, call deadlines). Sampling runs in the watched
  main loop with the service; worker calls run on a second connection in their own
  watched loop, so a slow answer never holds up the page.
- Test timers: `VENDETTA_TEST_RESOURCES_SLOW_MS`, `…_RESOURCES_HOLD_MS`,
  `…_DASHBOARD_RESOURCES_MS`.

## Page and nav

`page.rs` builds the page; `tests/fixtures/resources-*.json` are its output (checked by
`cargo test -p vendetta-resources`) and what the mocks and the chooser's tests draw.

- A host's section is `collapsed` only when there is more than one host.
- `nav` `status` is the busiest host's CPU, `tone: ask` on any warning. Each change resends
  the whole contributions list to every app, so it is republished only on a tone change,
  a 5-point move, or a minute after a smaller one (`page::Nav`).
- Warnings (tone `ask` on host, gauge, and a notice): < 30 GB free on a filesystem,
  memory > 90%, 5-minute load > core count.

## Figures

- CPU is a percent of all the host's cores for hosts, agents, and processes alike, so an
  agent's figure is its share of the host; a sandbox's is of its CPU limit when set.

## Figure elements

How `meter`, `sparkline`, and `table` draw on every client:

- Figures (`text`, end-aligned and mono cells) have digits of one width: an updating value
  never shifts its neighbours.
- Colour only carries meaning: no tone is the usage colour, `ask` a warning, `alarm` past
  it, `muted` off or stopped.
- `meter`: title, figure at the line's end, thin bar to `value`, `caption` beneath.
  `compact` (a section's `trailing`) is a fixed width so a row of them lines up.
- `sparkline`: no axes, oldest first, scaled to `max` (else the largest point), faint fill,
  `null` a gap; `bars` one bar per point. `caption` sits beside the title.
- `table`: cells are strings or spans; `align: end` columns are figures; `narrow: false`
  hides when narrow; a `muted` row is dimmed; `empty` shows with no rows.
