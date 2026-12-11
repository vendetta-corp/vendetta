# Performance

Vendetta runs all day beside the owner's agents, on a host with a thousand or more
processes, hundreds of history files, and phones on battery. Code that runs on a timer, in a
loop, over `/proc`, over the state folder, or on every streamed token runs millions of times a
day. Each rule below comes from a measured fix; the numbers are before → after.

## Wake on change, never on a short timer

Heavy work, such as a scan, a listing, a file write, or a redraw, runs when something changed.
A timer is a backstop measured in seconds or minutes, and the work it does on a quiet tick is
a cheap check.

- The Claude helper rewrote each agent's status record on every 250 ms poll of the Mod, though
  only `heartbeat_ms` moved. Each rewrite woke the worker's `control-events` thread, which
  reread the status folder. Now an unchanged record is rewritten every 2 s
  (`plugins/harness-claude/src/bridge.rs`, `BEAT`); a real change still writes at once.
  Bench at a 5 s beat (`--claude-records 12`): `control-events` 2.11 → 1.57% of a core idle,
  4.06 → 2.29% with 5 agents running; the worker tree 12.6 → 8.3% with 5 running.
- Keep a beat well inside the reader's freshness window. A 5 s beat against the worker's 5 s
  window let each record go stale for a moment before every rewrite: live, a running chat's
  topic flipped stale and back three times per 10 s, each flip a ~750 B frame to every device.
- The tmux host listed every pane each 500 ms. It now pipes new panes from tmux's
  `after-new-session`, `after-new-window` and `after-split-window` hooks, with a 30 s backstop:
  `list-panes` 0.79 → 0.19 per second idle.
- Plugin supervision polled each child with `try_wait` every 100 ms (~220 wakeups a
  second); a pidfd and an eventfd now wake it on exit (`crates/plugins/src/lib.rs`).
- The Personal Hub plugin listed agents every 3 s; it now lists after an `agents` event.

## Write only what changed

A save rewrites what changed, not the whole store, and skips the write when nothing did.

- The messaging router rewrote its 2.17 MB state file twice per progress edit to move a
  transcript cursor. Cursors and running-turn receipts now go to a small side file
  (`crates/chat-router/src/cursors.rs`): ~2 KB per save, 5.0 → 2.1 ms.
- The Resources page republished as CPU percentages flickered: 29 → 5 `ui` frames in 3
  minutes in the bench once its nav badge moved in steps (below: live it still sent 31).

## Send a device what changed

Every frame to the app goes to every phone and browser, often over a slow mobile link.

- A frame much like one before costs tens of bytes on the connection's deflate stream
  (`deflate: "stream"` in the hello, `plugins/app/src/app_server/serve.rs` `Sender`, the
  kit's `stream::Inflater`). 3 busy minutes on the bench: 307 → 140 KB to one device; over
  a 4 kB/s link a chat's state change shows in 340 ms, not 1,018 ms. Don't add a frame type
  that re-sends a large object per change without checking what it costs on the stream.
- A read the client polls or repeats names the etag of the answer it holds; the same answer
  comes back as `{etag, unchanged: true}` (`tagged_answer`). History was read again, ~30 KB,
  after every chat's state change.
- A figure that wavers (CPU, a count) moves in steps and not more often than a person reads
  it: Resources' nav badge went out 31 times in 3 minutes (58 KB to one device); it now
  moves at most every 20 s.
- A heartbeat stays well inside the reader's freshness window, or the reader flaps: the
  Claude helper's 5 s beat against the worker's 5 s window flipped running chats stale and
  back, a ~750 B topic frame each time, three times per 10 s.

## Share one process scan

Walking `/proc` reads one file per process: on the owner's host that is ~2,300 opens per
walk. One scan serves every reader: `Control::read` and the recent scan (`src/control/server.rs`,
`reads_recent_scan`), `Control::one_moment` for several reads in one call.

- `read_agent_progress` scanned on every call: 26.3 → 0.3 ms through the recent scan. Restart
  and limit-resume checks moved onto shared scans: 0.32 → 0.03% of a core.
- `agent_info` took four snapshots per call; machines' routes read `/proc` once more per
  running machine. Each now takes one.
- A recent scan goes stale on any launch, stop, or status change, so under load every read
  the coordinator relays (the listing that names an agent, then its read) scanned again:
  ~300–2,400 opens, plus the whole table (~2,400) for a progress, todos, or question read.
  The coordinator's link now reads on a scan up to a second old whatever changed but a launch
  (`RELAYED_READ`): 0 opens (#348). A new reader must not add a scan of its own; one that can
  live with a scan a second old says so explicitly.
- `deletions_list` read each request's process, twice; many requests name one process. Each
  process is read once per call: 201 requests of 2 processes, 400 → 2 opens.
- `vendetta_protocol::process::opens()` (feature `test-hooks`) counts this thread's `/proc`
  opens: tests hold a read to its cost with it.

## Memoize per pass, or for a few seconds

A value that cannot change within a pass is computed once per pass. A lookup that rarely
changes is kept for a bounded time, never forever.

- The project-files reconciler, every 1 s, asked each folder's default branch twice and each
  agent's runner once per agent: ~1,150 syscalls a pass. It now asks each once per pass
  (`src/projects/reconcile.rs`, `refs`, `runs_here`). Live per 10 s: readlink 3,356 → 1,322,
  read 1,772 → 514, openat 722 → 112.
- Listing plugins resolved `/proc/self/exe` and searched `PATH` for every plugin on every call:
  453 readlinks and ~650 stats per 2 s. The executable's path is read once, a program lookup
  kept 10 s (`crates/plugins/src/lib.rs`, `has_program`). Live: readlink 2,265 → 105 per 10 s.
- An unchanged history folder's listing is reused for at most 2 s: the Overview statted every
  transcript (~2,200) on each call; live it now stats ~24.
- `list_projects` read the config ~274 times per call; it now reads it once.

## Redraw only what changed

A UI reads the narrowest state that holds what it shows. On iOS, a view that reads
`model.state` redraws on every change anywhere: read `model.listing` (set only when the lists
change) or `model.feed(topic)` (one chat's latest message, queue, and progress).

- The home list's menu read the state's admin flag and each row read its preview from the state.
  Over 20 streamed updates in one chat, the home list and every other row redrew 40 times.
  Now the list redraws once and other rows not at all
  (`AppModelTests.testAStreamingTurnRedrawsOnlyItsOwnChat` pins it).
- One home redraw asked for the listing's tree three times: 0.699 → 0.002 ms at 150 chats once
  `Listing` built each tree once. Pickers that built `ChatState.tree` (3.2 ms) per token now
  read the listing.
- A tool start rebuilt the whole listing: `Listing.holds` skips it when only tools changed,
  0.65 → 0.001 ms at 1,168 chats.
- The web keeps a `ui` list that arrives equal to the one it has, so nothing rerenders.

## Bound every watched loop

The worker, scheduler, and plugins exit when a loop's `Heartbeat` stays quiet past its limit
(`crates/protocol/src/watchdog.rs`), and their supervisor restarts them. Every blocking call in
such a loop has a timeout below that limit, and a pass does a bounded amount of work: page large
reads, cap batch sizes, and move slow calls to their own connection or thread.

## Allocate less on hot paths

Every process with a heartbeat uses one glibc arena (`few_arenas`), so its threads share one
malloc lock. That keeps the worker's heap small (arena max 1: bench anon 23.7 → 22.7 MB), but a
thread that allocates in a tight loop makes the others wait: live, 5,126 futex calls in 3 s on
that lock, from the threads doing full scans (#349). Reuse buffers in loops; avoid building
large intermediate collections per call.

## Keep JSON as text

A `serde_json::Value` object costs a 640-byte B-tree leaf however small it is. Plugin pages kept
as values took 6.66 MB live; kept as text, 0.74 MB (`crates/plugins/src/ui.rs`). The app plugin
kept two parsed copies per open page; now it keeps text and a hash per node: RSS 48.0 → 25.7 MB,
CPU 2.67 → 1.11% (`tests/app_pages_bench.py`). Parse what you read, keep what you pass along as
text.

## Spawn and connect less

- Each machine's link ran `docker exec` (~38 MB RSS a process); it now talks to the engine's
  API socket.
- Coordinator relays ran as 11 helper processes (~115 MB RSS); they now run in the worker.
- Harness plugins start only when their program is on `PATH`.

## Measuring

- `tests/server_bench.py` runs an owned worker under load: control-method timings, the app's
  snapshot and reconnects, the worker tree's CPU and PSS idle and with agents running, thread
  CPU, and app frames. Flags that match the owner's host: `--history 1100 --processes 1500
  --claude-records 12` (`--claude-beat` sets the helpers' rewrite interval), `--seconds 240`
  or more for CPU windows. `--strace THREAD` counts a thread's syscalls; `--perf THREAD`
  samples it (itest build). Compare a base build with a change in the same load, interleaved.
- Per thread on a live process: read `/proc/PID/task/TID/stat` ticks over 20–30 s for CPU, and
  `sudo strace -c -p TID` for syscall counts. Attribute calls to a method by the last request
  read on that connection's thread.
- VendettaKit: `VENDETTA_BENCHMARK=1 ios/scripts/kit-test.sh --filter BenchmarkTests`. Redraw
  counts: `AppModelTests`.
- The app link: `server_bench.py` prints `app wire total`, a streaming client beside one
  reading per-frame, each reading history on state changes; `--throttle KBPS` puts both on a
  slow link and prints how long a state change takes to show on each.
- Nightly: `.github/workflows/perf.yml` runs `tests/perf/nightly.py`: three
  `server_bench.py --counts` runs and the kit's benchmarks, medians held to
  `tests/perf/baseline.json`. A regression past its tolerance fails the run and files or updates
  one GitHub issue per metric. `--counts` gives per-request syscall counts (`/proc` stat opens,
  stats, history stats), which barely move between machines; prefer adding a count to a timing.
  Change a baseline on purpose: download the run's `perf-results` artifact, run
  `python3 tests/perf/nightly.py --compare perf-results.json --update-baseline`, and commit
  it with the change that moves the cost and the reason.
