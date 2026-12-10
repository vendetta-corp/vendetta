# Plugin UI: resources

`plugins/resources`, the Resources page: each worker host's CPU, memory, disks, network,
agents, and sandboxes, as a [plugin page](plugin-ui.md) drawn with `section`, `meter`,
`sparkline`, and `table`.

## Sampling

- **This host**, every 2 s: `/proc/stat` (total and per core), `/proc/loadavg`,
  `/proc/meminfo`, `/proc/uptime`, `/proc/net/dev` (physical interfaces: not `lo`,
  `veth*`, bridges, or tunnels), and `statvfs` of the mounts that matter: `/`, `/home`,
  and the container runtimes' storage, each once per filesystem. History keeps 10 s
  averages for 15 minutes (90 points).
- **Agents**, every 10 s: each of this worker's own agents (`list_agents {local: true}`),
  by its `vendetta-agent-*` scope's cgroup (`cpu.stat`, and the resident memory of its `cgroup.procs`), read through
  `/proc/PID/cgroup`; an agent outside a scope is left out. **Processes**: the five
  busiest names of `/proc/*/stat`, each name's processes summed.
- **Sandboxes**: the worker's `sandbox_stats` ([protocol](../protocol.md#resources)) every
  10 s, disk every 10 minutes: the provisioner's `stats` (`docker`/`podman stats
  --no-stream`, `ps --size`; on an attached host, `vendetta sandbox attached stats`).
- **Fleet**: with a coordinator linked, the other workers' `snapshot`s through
  `fleet_resources`, every 10 s; an enrolled worker that does not answer (not linked, or
  its call failed) comes `unreachable` and is listed so, even if never seen.
- The page is published every 2 s; the worker passes on only the nodes that changed, and
  messaging only to devices with the page open.
- macOS: the host is listed as not supported yet; sandboxes still show.

Every read is bounded (a file of at most 256 KiB, a call's deadline). The samples run in
the watched main loop, which also answers the service; the worker's calls (agents,
sandboxes, the fleet) run on a second connection in their own watched loop, so a slow
answer never holds up the page. `VENDETTA_TEST_RESOURCES_SLOW_MS` shortens the 10 s pass
for owned tests.

## Nav

`nav` contribution `resources`: label "Resources", icon `chart`, `key: "f"`, `order` 40,
`on {page: "resources"}`, `status` the busiest host's CPU over the last 10 s (`"34%"`), `tone: ask` while any
host has a warning. Every change reaches each app as a whole contributions list, so it is
set again when its tone changes, its CPU moves 5 points from the figure shown, or a minute
after a smaller change (`page::Nav`).

## Nodes

| Key | Node |
|---|---|
| `top` | `stack`: `head`, `notices`, `hosts` |
| `head` | `header` "Resources", subtitle "3 hosts · 1 needs attention" or "3 hosts · all fine" |
| `notices` | `list`, `notices`, of `warn:HOST:KIND` `notice`s: kicker the host, text the warning, tone `ask` |
| `hosts` | `stack` of `host:HOST`, this worker's first, then the others by name |
| `host:HOST` | `section`: title the host's name; subtitle "16 cores · up 3 d 4 h · load 1.20" (or "Unreachable", "Not supported on macOS yet", "Measuring…"); tone `ask` with a warning, `muted` unreachable, none otherwise; `trailing` `g:HOST:cpu`, `g:HOST:mem`, `g:HOST:disk`; `collapsed` with more than one host; children below |
| `g:HOST:cpu`, `:mem`, `:disk` | compact `meter`s "CPU", "RAM", "Disk": percent used (disk: the fullest filesystem), tone `ask` past its warning |
| `meters:HOST` | `grid` (`min_width` 32) of `m:HOST:cpu` ("CPU", "34%", caption "load 1.20 0.90 0.80"), `m:HOST:mem` ("Memory", "19.1 / 31.2 GiB"), `m:HOST:swap` ("Swap"), `m:HOST:disk:N` (title the mount, "210 GiB free", caption "of 1.8 TiB", "· containers" when the runtime's storage is there) |
| `history:HOST` | `grid` (`min_width` 32) of `sparkline`s `s:HOST:cpu` (max 100), `s:HOST:mem` (max 100), `s:HOST:rx` ("Download"), `s:HOST:tx` ("Upload"), caption "15 min", text the latest |
| `cores:HOST` | `sparkline`, `bars`, "Cores", one point per core (max 100), text "3 of 16 busy" |
| `agents:HOST` | `table` "Agents": Agent, Project (`narrow: false`), CPU, Memory; the 8 busiest; empty "No agent in a scope" |
| `procs:HOST` | `table` "Processes": Process, CPU, Memory; the 5 busiest |
| `sandboxes:HOST` | `section` "Sandboxes" (nested): `mt:HOST` `table` Sandbox, State, CPU, Memory, Disk (`narrow: false`); stopped rows `muted`, a figure not read yet "—" |

An unreachable host has only its title line, subtitle "Unreachable since 14:02", tone
`muted`; an unsupported one its title line and its sandboxes when read. Before the first
sample each host is its title line, "Measuring…". A host's section is `collapsed` only
when the page lists more than one.

## Figures

- CPU: whole percent of all cores (`34%`), for hosts, agents, and processes alike, so an
  agent's figure is its part of its host's; a sandbox's of its CPU limit when it has one.
- Memory and disk: GiB with one decimal under 100, whole above, TiB from 1024 GiB
  (`19.1 GiB`, `210 GiB`, `1.8 TiB`); MiB under 1 GiB.
- Network: MB/s with one decimal (`1.2 MB/s`), KB/s under 1 MB/s.
- Uptime: `3 d 4 h`, `5 h 12 m`, `12 m`.

## Warnings

Tone `ask` on the host, its gauge, and a notice:

| Kind | When |
|---|---|
| `disk` | a filesystem under 30 GB free: "12 GiB free on /home" |
| `memory` | memory over 90% used: "Memory 94% used" |
| `load` | the 5-minute load over the core count: "Load 18.2 on 16 cores" |

## The Overview card

`plugins/dashboard` calls the `resources` service's `summary` (at most every 10 s) and adds
`strip:resources` to its `strip`: a `row` "Hosts" whose spans are each host's name and
"CPU 34% · RAM 61% · Disk 84%", toned `ask` with a warning, `on {navigate: {plugin_page: {plugin: "resources", page: "resources"}}}`; and `notice:resources:HOST:KIND` notices for
the warnings, before the others.

## Fixtures

`tests/fixtures/resources-page.json` (four hosts: warnings, fine, macOS, unreachable),
`resources-page-measuring.json`, and `resources-nav.json` are what the plugin's page
builder makes (`cargo test -p vendetta-resources` checks them); the web and iOS mocks and
the chooser's tests draw them.

## Files

- `plugins/resources/src/sample.rs`: parsers of `/proc` and cgroup v2 text, and `statvfs`.
- `host.rs`: this host's sampler (2 s and 10 s passes, history, agents, processes, disks).
- `snapshot.rs`: a host's figures, as `snapshot` answers and the fleet carries them.
- `page.rs`: the page, warnings, nav entry, and summary; `format.rs` the figures.
- `main.rs`: the loops, the service, and the fleet's states (off, unreachable since).
- The worker's side: `src/control/methods/resources.rs`, `people::sandboxes::stats`,
  the provisioners' `stats`; the Overview's card: `plugins/dashboard/src/resources.rs`.

## Validation

The gate runs only fast Rust and unit tests; the integration tests below run at Deploy, and by hand (`tests/slot --integration python3 tests/X.py`) when you change what one checks.

`cargo nextest run -p vendetta-resources -p vendetta-dashboard -p vendetta-provision-docker`,
`python3 tests/resources.py` (owned worker, a fixture agent in its scope, an owned
coordinator with three workers), `python3 tests/sandboxes.py` (`sandbox_stats` on an owned
container), and the renderers' checks in [Plugin UI](plugin-ui.md#validation).

## Figure elements

- **Figures.** `meter`, `sparkline`, and `table` are for measurements
 . Labels are sans;
  figures (`text`, end-aligned cells, mono cells) are mono with tabular digits, so a value
  that updates never shifts what is beside it. Colour only means something: no tone is the
  neutral ink, `ask` a warning, `alarm` past it, `muted` off or stopped.
- A `meter` is a title, its figure (`text`) at the end of the line, a thin bar filled to
  `value`, and `caption` a quieter line under it. `compact` (a `section`'s `trailing`) is
  the title and figure over a short bar, a fixed width each so a row of them lines up.
- A `sparkline` is a calm line, no axes, oldest point first, scaled to `max` (else the
  largest point), with a faint fill under it; `null` leaves a gap. `bars` draws one bar
  per point side by side, such as a sandbox's cores. Its title and figure sit above it,
  `caption` (such as "15 min") beside the title.
- A `table` is a ruled grid: a cell is a string or a span (`{text, tone?, mono?, faint?}`),
  `align: end` columns are figures; `narrow: false` hides a column when narrow. A row's
  `tone` `muted` dims it. `empty` shows with no rows.
