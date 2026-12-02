# Plugin UI: resources

`plugins/resources`, the Resources page: each worker host's CPU, memory, disks, network,
agents, and machines, as a [plugin page](plugin-ui.md) drawn with `section`, `meter`,
`sparkline`, and `table`.

## Sampling

- **This host**, every 2 s: `/proc/stat` (total and per core), `/proc/loadavg`,
  `/proc/meminfo`, `/proc/uptime`, `/proc/net/dev` (physical interfaces: not `lo`,
  `veth*`, bridges, or tunnels), and `statvfs` of the mounts that matter: `/`, `/home`,
  and the container runtimes' storage, each once per filesystem. History keeps 10 s
  averages for 15 minutes (90 points).
- **Agents**, every 10 s: each listed agent of this worker's, by its `vendetta-agent-*`
  scope's cgroup (`cpu.stat`, `memory.current`), read through `/proc/PID/cgroup`; an agent
  outside a scope is left out. **Processes**: the five busiest of `/proc/*/stat`.
- **Machines**: the worker's `machine_stats` ([protocol](../protocol.md#resources)) every
  10 s; disk every 10 minutes.
- **Fleet**: with a coordinator linked, the other workers' `snapshot`s through
  `fleet_resources`, every 10 s.
- The page is published every 2 s; the worker passes on only the nodes that changed, and
  messaging only to devices with the page open.
- macOS: the host is listed as not supported yet; machines still show.

Every read is bounded (a file, a 4 KiB cgroup value, a call's deadline) and runs in the
watched main loop.

## Nav

`nav` contribution `resources`: label "Resources", icon `chart`, `key: "f"`, `order` 40,
`on {page: "resources"}`, `status` the busiest host's CPU over the last 10 s (`"34%"`), `tone: ask` while any
host has a warning. Set again only when its text or tone changes.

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
| `machines:HOST` | `section` "Machines" (nested): `mt:HOST` `table` Machine, State, CPU, Memory, Disk (`narrow: false`); stopped rows `muted`, a figure not read yet "—" |

An unreachable host has only its title line, subtitle "Unreachable since 14:02", tone
`muted`; an unsupported one its title line and its machines when read. Before the first
sample each host is its title line, "Measuring…". A host's section is `collapsed` only
when the page lists more than one.

## Figures

- CPU: whole percent of all cores (`34%`); a machine's of its limit when it has one.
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
