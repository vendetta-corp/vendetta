# Plugin UI: resources

`plugins/resources`: each worker host's CPU, memory, disks, network, agents, and
sandboxes as a [plugin page](plugin-ui.md). Worker side: `src/control/methods/resources.rs`,
`people::sandboxes::stats`, the provisioners' `stats`.

## Sampling

The intervals are `main.rs`'s constants.

- This host: `/proc` and `statvfs`, once per filesystem; network counts physical interfaces only.
- Agents: this worker's own, measured by their `vendetta-agent-*` scope's cgroup; one outside
  a scope is left out.
- Fleet: other workers' `snapshot`s via `fleet_resources`; an enrolled worker that doesn't
  answer is `unreachable`: its figures are held a while, "As of" their time.
- macOS (`macos.rs`): kernel calls only, never a spawned tool; an agent is its process tree.
- Every read is bounded. Sampling runs in the watched
  main loop with the service; worker calls run on a second connection in their own
  watched loop, so a slow answer never holds up the page.
- Test timers: `VENDETTA_TEST_RESOURCES_SLOW_MS`, `…_RESOURCES_HOLD_MS`,
  `…_DASHBOARD_RESOURCES_MS`.

## Page and nav

`page.rs` builds the page; `tests/fixtures/resources-*.json` are its output (checked by
`cargo test -p vendetta-resources`) and what the mocks and the chooser's tests draw.

- A host's section is `collapsed` only when there is more than one host.
- `nav` `status` is the busiest host's CPU, `tone: ask` on any warning. Each change resends
  the whole contributions list to every app, so `page::Nav` holds small moves back.
- A warning is tone `ask` on host and gauge, and a notice (`HostView::warnings`).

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
- `table`: `align: end` columns are figures; a `muted` row is dimmed.
