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
- The Claude Mod polled its helper every 250 ms and posted its state every 500 ms. For each
  `$.http.fetch` Claude lists its `sessions` folder and reads every file in it, so an idle
  session cost more with each session beside it, and with each file a restarted container left.
  The helper now holds one poll until a command comes, 60 s at most in an idle session and 20 s
  in any other, and an unchanged state is not sent again. Posts of an idle session: 360 → 3 a
  minute. With 951 session files, on top of
  Claude alone: 14.4 → 0.7% of a core each (2.1.356), 18.4 → 1.4% (2.1.337); 11,430 → 97 reads a
  second. `bridge.test.mjs` counts an idle minute's posts and native calls.
- What the Mod still posted to its helper now goes over a pipe (`$.process.open`), a line for each event.
  One exchange, in million instructions of Claude: 3.3 posted with nothing else open and about 27 beside
  100 open Claudes, 0.9 on the pipe with either (2.1.358, a Mac).
- Keep a beat well inside the reader's freshness window. A 5 s beat against the worker's 5 s
  window let each record go stale for a moment before every rewrite: live, a running chat's
  topic flipped stale and back three times per 10 s, each flip a ~750 B frame to every device.
- The tmux host listed every pane each 500 ms. It now pipes new panes from tmux's
  `after-new-session`, `after-new-window` and `after-split-window` hooks, with a 30 s backstop:
  `list-panes` 0.79 → 0.19 per second idle.
- Nearly every process woke 4 to 20 times a second to look at a flag, a deadline or a queue. A loop now
  waits for what it acts on: an event or a `Waker` (`Client::next_event`), a `Chime`, or its own next
  deadline, and `QUIET` (30 s) at most; being asked to end cuts each short (`crates/protocol-rt`). Worker and
  plugins with 5 idle Claude agents: 242 → 69 wake-ups a second, 1.23 → 0.98% of a core; with none
  223 → 53, 0.80 → 0.50%. The rest of the CPU is mostly the 2 s agent scan. `wake.idle.*` in
  `tests/perf/nightly.py` guards it.
- The Claude Mod asked Claude for its session, subagents, mode, usage and commands every 2 s or so while
  nothing happened, and its poll came anew every 20 s, each request waking Claude's threads some 110 times.
  A quiet session now looks every 30 s: what starts something is an event, which sets the 500 ms beat back
  at once, and Claude says itself when the mode (`state.set`) or the usage (`session.measure`) moves. An idle
  session's poll is held for 60 s; a command still ends it at once. What the Mod adds to an idle Claude,
  three sessions over ten minutes old: 12.0 → 3.1 wake-ups a second, 0.153 → 0.038% of a core.
- An agent scan ran tmux twice, for the panes and for their input marks; one listing now reads both.
- Plugin supervision polled each child with `try_wait` every 100 ms (~220 wakeups a
  second); a pidfd and an eventfd now wake it on exit (`crates/plugins/src/lib.rs`).
- The Personal Hub plugin listed agents every 3 s; it now lists after an `agents` event.
- The message log reads nothing in a worker's first 30 s but the chats a client just read from. Its thread
  spun until then, as the flag that wakes it was cleared only by the work it put off. An idle worker's CPU
  in its first 25 s: 26.9 → 0.4 s. A flag that ends a rest is cleared by every pass.
- The app's server follows the message log for its chats' lines (`plugins/app/src/app_server/live_log.rs`):
  it asks after a `chat_log` event, rests 500 ms so what comes meanwhile goes in one call, and waits 5 s
  after an error. No calls while nothing is written; 1.6 a second at 3.3 writes a second, 1.8 at 9.5, for
  0.2 to 0.3% of a core (Mac mini, debug build, one chat, the stand-in worker's answers included).
- A `log` event waits at most 250 ms, on the hub's changes and every 50 ms, and only while a message sent in
  the last 10 s has no name for its row.

- A sandbox reported two records of one project, so each merge of its report set the project's checkouts
  twice and ended as it began, yet counted as a change: every 5 s the file was written and every worker of
  the fleet was told `projects`, on which each chooser, app and worker listed everything again. What says it
  changed compares what it ends with to what it began with (`merge_from`). Live, by the half second around
  each event: a worker 17 to 24% of a core for a second, 3 to 5% between, so 2.5 to 4 of its 7%; the
  coordinator 13% for a second, 1.6% between. When something idle works at a steady beat, subscribe and
  look at which event comes at it.

## Write only what changed

A save rewrites what changed, not the whole store, and skips the write when nothing did.

- The messaging router rewrote its 2.17 MB state file twice per progress edit to move a
  transcript cursor. Cursors and running-turn receipts now go to a small side file
  (`crates/chat-router/src/cursors.rs`): ~2 KB per save, 5.0 → 2.1 ms.
- The messaging router worked out what each chat shows on every tick, twice a second. It does
  so only after a save, a changed listing or a history or deletions event
  (`Router::sync_chats`): 1.9 → under 0.4 ms a quiet tick with 1,670 chats.
- The message log is written as a client reads new words, not every 5 s, and each write waits for
  the disk (`synchronous = FULL`). On a Mac mini (M1), 5 agents, each at the pace of the busiest
  two minutes of a real chat (4.5 answers a second together): 1.0 → 3.3 writes a second, 58 → 150 KB
  a second to its journal, its thread 0.13 → 0.3% of a core. At eight times that pace 9.5 writes a
  second and 0.8%: it rests nine times as long as it worked, and what came meanwhile goes in one.
- The iPhone saved its chats once events paused for 0.8 s: never while agents worked. It saves them 60 s after
  the first change at the latest (`AppModel.saveLimit`), only the chats that changed, off the main thread; the
  server sends again what was not saved. 12 agents at work, 100 chats of 400 messages (simulator, optimized):
  7.8 MB and 30 to 60 ms of CPU a save, so 0.13 MB a second (1.5 at a limit of 5 s); the main thread works as
  long as without it, 81 ms a second. With 20 messages a chat: 0.6 MB a save. The owner's own message is
  written at once, alone, on the main thread: 4 ms.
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
- Live edits (code diffs in a running turn) are the one large object in a progress
  frame, so each is capped (6 files, 40 lines and 4 KiB a file), worked out from the tool
  input the transcript read already holds (no extra scan, `git`, or watch), sent whole once,
  and after that only as a status (`ProgressDelta.edits`, no `files`). A connection that
  turned them off is sent none (`Sender::text`), and a worker poll computes them only
  for a client that asked (`content.edits`). The router keeps at most 96 per turn, in
  memory.
- A tool call's input and output (`tool_detail`) are never in a progress frame: a tool line
  carries a 13-byte key, and the client asks for the call when the owner expands it. The worker
  reads the transcript backwards from its end in 2 MiB chunks, the newest 64 MiB at most and
  2 s at most (`served/tool_detail.rs`), parsing each record once, and stops at the chunk
  holding the call (a page-cache read and about 0.3 s of parsing at the far end; 256 MiB
  cost four times that for every expand of an old call). The app plugin reads at most 2
  calls at once per connection and 3 in all, on threads that take no request slot, and
  refuses the rest `busy`. Nothing of it is kept; the answer is at most 16 KiB of input and
  4 KiB of output. Don't push a call's output with progress.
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
- `vendetta_protocol_rt::process::opens()` (feature `test-hooks`) counts this thread's `/proc`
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
- An unchanged history folder's listing is reused for up to 60 s: the Overview statted every
  transcript (~2,200) on each call; live it now stats ~24. Every writer there renames its file in,
  which changes the folder's own times. `file_wake::Changes` likewise looks at the folder alone
  before its backstop has a caller read every file.
- What was observed of a process stays so: its journal, once found, is remembered
  (`history::was_observed`), not looked for by every listing for every row.
- A live transcript is looked at once inotify tells of a write in its folder
  (`file_wake::Wake::quiet`), else every 10 s; the publisher looked at each every 250 ms.
  With the two above, idle looks at history files: 31,929 → 10,011 a minute in the nightly's bench.
- `list_projects` read the config ~274 times per call; it now reads it once.
- A conversation's title is asked for when a file its harness named changed, at most every 5 s,
  off the scan. One not recorded yet, which its harness looks through its folders for, is asked
  about after 5, 10, 20, 40, then 60 s until its agent does something
  (`crates/agents/src/agents/discovery/live.rs`, `Known`). Claude's title is read from its
  transcript's last 256 KiB, 2 MiB at most.

- The saved projects were copied for each root on every pass of the reconciler, 1% of a core on a worker
  with a hundred projects; readers share one (`StateCache::shared`).

## Redraw only what changed

A UI reads the narrowest state that holds what it shows. On iOS, a view that reads
`model.state` redraws on every change anywhere: read `model.listing` (set only when the lists
change) or `model.feed(topic)` (one chat's latest message, queue, and progress).

- The chooser drew its whole frame every pass, 10 a second and up to 30 with a pane in the preview, and placed
  the same panes again every second. It draws what is new, and once a second for ages; for 10 s after a
  key every pass, as what a key set off may come without a wake (`event_loop/preview.rs`, `Frames`). A
  capture like the last is not parsed. Mac, 119 rows, a still pane: 1.12 → 0.35% of a core.
  `cpu.idle.chooser` in `tests/perf/nightly.py` guards it.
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
- The web's rows came from the kit as new objects each time, so one change in a chat drew all its
  rows again, and each row with pictures grouped the whole chat's media for a menu nobody had
  opened. `chat.rows` keeps what reads as before (`kit/kept.ts`), and a row asks for the media as
  its menu opens. Its list worked out its trees and sections for every message anywhere: `tree`
  and `sectionsNow` keep theirs while the chats they are made of are the same. A chat of 600 rows
  drawn, 12 agents streaming, CPU slowed four times, medians of three: a letter typed
  5,560 → 248 ms, Enter to the message shown 387 → 224 ms, scrolling 1 → 6 fps; an event
  elsewhere, 35 → 24 ms of script (`redraws.test.tsx` pins both).
- The web's accent faded to a chat's project colour as a transition of `--accent` on the root, which
  restyled the whole page for each frame of it. It changes at once. Opening a long chat, CPU slowed
  four times, medians of four: 658 → 368 ms busy, 312 → 75 ms of it style.
- iOS chats were a SwiftUI lazy stack whose every row reported its place (`onGeometryChange`),
  and the hidden home list redrew for every message elsewhere (rows and menus read `model.state`).
  Now a chat is a `UICollectionView` that draws a row again only when its look changes, and the
  covered home list holds still (`AppModel.homeCovered`). Simulator, app alone, 20 agents of
  2,000 messages (`MockPerf`): following a chat while 20 agents stream at the server's pace,
  27 → 58 fps, hitches 539 → 37 ms/s, main thread 24.7 → 4.9 ms a frame; opening a chat while
  5 agents stream, 1.4–3.4 s blank and a rebuilt list → none.
- An iOS view that keeps its global frame is told of every step as a swipe moves its screen with
  the finger: keep only the sides it uses. A chat kept its whole frame for its message box
  (`ChatPlace`), so a swipe back laid the box and its bars out again each frame. Simulator, release
  build, 100 chats, medians of 7 to 16 swipes (`ChatPerfUITests.testPerfSwipe`): with 12 agents at
  work, frames late by 246 → 152 ms a swipe and the main thread 621 → 514 ms; with none, 133 → 106
  and 552 → 388 ms.
- The iPhone's badge counted every chat's unread messages again at each event. It adds up the counts
  its feeds hold (`AppModel.unreadCount`). Simulator, release build, 100 kept chats of 450 unread
  messages: the main thread's work in the 17 s after a start 14.3 → 5.5 s, frames late by
  2.6 → 0.5 s. With less unread it gains less.
- The project's screen, search, the sheets that pick an agent and the forms went through every
  chat each time they were drawn, a letter typed or a count that changed included. A
  `WorkedOut` keeps what a screen lists until the listing (told apart by identity, not chat by
  chat) or the words change; counts over all chats are `Listing.roll`, worked out once per
  listing. At 600 chats (`ManyChatsTests.testWhatRedrawsCostEachScreen`, debug), a redraw with
  the same chats: the @ list 5.8 → 1.1 and 1.5 ms (two runs after), a manager's sheet 12.3 → 4.9
  and 4.3 ms; a chat's change on a project's screen 43.8 → 27.2 and 28.3 ms. The other screens
  show no gain: on a busier computer they measured the same or slower. Working lists out in
  `onChange` and setting state instead draws the screen twice for each change of a chat.
- A chat drawn from the message log is drawn on from the first row that changed
  (`crates/kit/src/live_log.rs`): a word the agent says draws no row again, a new row only itself,
  and what a row names (`source`, `about`, a decided call) is looked up by key, never searched for.
  Release, M-series Mac: a word at 500 / 5,000 rows 1.5 / 12.8 → 0.003 ms, at 20,000 with
  a decision for every fifth row 120 → 0.006 ms; the first drawing of 5,000 takes 7 ms.
  `a_word_more_draws_no_row_again` counts the rows.
- An alert's sound set up `AVAudioSession` and `AVAudioPlayer` on the main thread; a simulator
  without audio held it ~25 s per call (a 30 s freeze in the UI tests). They run on their own queue.

## Bound every watched loop

The worker, scheduler, and plugins exit when a loop's `Heartbeat` stays quiet past its limit
(`crates/protocol-rt/src/watchdog.rs`), and their supervisor restarts them. Every blocking call in
such a loop has a timeout below that limit, and a pass does a bounded amount of work: page large
reads, cap batch sizes, and move slow calls to their own connection or thread.

A socket timeout restarts on every byte, so a peer trickling one a second holds a call for good:
a socket exchange ends by one deadline (`vendetta_protocol_rt::bounded::Within`, which waits in
`poll` and moves bytes without blocking). It costs one `poll` per read or write; on the bench
(`--history 1100 --processes 1500 --claude-records 12 --counts`) per-call counts stayed equal
and the worker 2.20 → 2.10% of a core idle, 7.55 → 6.80% with 5 running, within noise.

A stop waits for the changes under way, never for a read (`reads_recent_scan`): the stop ends the
read's connection, so its answer has no one to reach. A read the stop itself set off, such as the
app's `people_overview` as its links dropped, held every worker restart about 10 s; a held stop
logs each call it waits on and the calls that call makes in turn. `people_overview` also probes
unlinked people's endpoints all at once within 300 ms, and none once the worker stops.

## A thread per job under way, not per connection

An idle connection, subscriber, channel or listener holds no thread of its own: it waits in a
poller, and a thread takes it only while there is work. `control-poll` parks the control
socket's connections between requests and hands a ready one to the `control-connection` pool
(`crates/base/src/park.rs`), which starts at most 8 threads at once and more only for a job
that waited 2 ms, so a long call holds up nothing and a burst starts no crowd (glibc keeps the
stacks of threads that ended). A thread that answered waits 2 ms for the next request before
it parks the connection: back to back calls pay no hand-off. One `control-subscriber` thread
writes every connection's events without blocking (`crates/base/src/conduit.rs`); a slow reader gets `resync`,
and stalls nobody else. A coordinator link reads all its channels on one `link channels`
thread, and the mirrored proxy sockets share one `proxy accept` thread. Bench, 100 more
subscribed connections idle:

- Worker threads 71 → 271 before, 49 → 49 after; PSS 185–210 → 25–61 KB a connection, and
  once they closed, 79.4–81.0 → 66.6–68.8 MB. Live, the owner's worker ran ~255 threads, 83 of
  them connections and subscribers.
- Unchanged within noise: control-method medians (`list_agents` 1.1–1.4 → 1.2 ms), the worker's
  CPU with 5 agents running (5.5–6.9 → 6.0–6.4%), a state change reaching the app (41–50 →
  43–46 ms median).

That thread also keeps the login connections waiting for the coordinator, looked at together every
50 ms and whenever the link or its word changes, and reads refused requests as they come: each of
both held a thread, the refused without a bound. One listener on a Mac, three runs each: 64 waiting
67 → 3 threads in the process, 9.3–11.2 → 1.3–1.4 ms of CPU a second (unoptimized build); with 180
refused clients that stay silent too, 247 → 3.

Link pipes, each a proxied Claude or git connection, held two threads on each end for their
whole life and a `pipe connect` thread to join one. One `link pipes` thread per link now waits on
every pipe's socket in an edge-triggered poller, copies each as it is ready and the window lets
(a turn yields after two windows, both ways together), and connects and writes the header under the same deadline
(`crates/link/src/pipes.rs`). It outlives its last pipe by `PIPES_LINGER` (10 s), unless its link ends: a cold thread
per request cost a 4 MiB request about 1 ms. Oneshot arming, copying off the pipe's lock and
waking the reader at half a window were each measured slower and dropped. Interleaved, main →
after:

- `tests/coordinator_proxies.py`, three interleaved triples: main → main with blocking proxy
  listeners → after. Requests of 1 KiB and 64 KiB one at a time, p50 25.1 → 12.1–13.0 →
  12.9–13.0 ms, p99 25.5–27.1 → 14.1–14.3 → 14.1–14.2 ms; a streamed answer's first byte p50
  24.9 → 12.0–12.8 → 12.8–12.9 ms; 20 requests of 4 MiB one at a time p50 25.0–27.9 → 18.1–19.9
  → 18.0–19.9 ms; one 32 MiB request 366–448 → 448–549 → 552–587 MiB/s. 24 requests of 4 MiB at
  once 558–596 → 439–587 → 629–641 MiB/s, with peak threads worker 151–152 → 153 → 106,
  coordinator 99 → 99 → 52.
- `crates/base/src/link/mod.rs` `pipe_requests_bench` (release, two links in one process, the
  coordinator's join): request p50/p99 1 KiB 136–163/239–269 → 89–98/122–154 µs, 64 KiB
  199–232/281–324 → 143–165/198–237 µs, 4 MiB 4.7–4.9/6.2–8.1 → 3.8–4.6/4.8–5.9 ms.
- `crates/link/tests/pipe_bench.rs` (release, both ends in one process), three pairs: 128 pipes
  open, 512 → 2 threads; echoing all at once 777–844 → 706–760 MiB/s at ~5 → ~2.7 CPU s/GiB and
  ~210 → ~125 MB anon; one pipe 771–819 → 831–997 MiB/s; 4 MiB requests p50 5.1 → 3.8–4.9 ms;
  64-byte round trip unchanged. All pipes' encoding runs on one thread per end, so the 128-pipe
  aggregate is that thread's.

A proxy listener (`crates/git-proxy/src/listen.rs`: every Claude and git socket a target
connects to) looked for a connection every 25 ms, which every request waited on, so request
latency came in 25 ms steps. It now blocks on its socket's poller, edge-triggered, and stop and
handover wake it.

Pool threads serve any connection, so a connection's memory spread over every arena and, at eight
arenas, the threads waited on each other's malloc lock: `--probe 6` made 1.7–5.4 M futex calls a
run against base's 0.27–0.42 M, nearly all in a burst when the agents started, and `list_history`
p99 rose to 22–48 ms. A warm floor of 8 threads made it worse (8.2 M). Twelve arenas end the wait;
handing a connection back to the thread that answered it last, when that one is idle, keeps its
memory in one arena (without it, worker anon PSS rose 8–16 MB). Interleaved pairs, `--history
1100 --processes 1500 --claude-records 12`, base → after:

- `--probe 6`, six pairs: futex calls 0.22–0.34 → 0.16–0.27 M a run; worker CPU with 5 running
  23.2–25.6 → 24.4–26.5% of a core; anon PSS with 5 running 48.0–52.1 → 49.3–58.4 MB.
- `list_history` p99, median of the six, idle 15.6 → 16.9 ms, 5 running 16.3 → 19.8 ms; p50 with 5
  running 7.8–8.4 → 8.1–8.7 ms. `list_agents` p99 idle 9.1 → 6.6 ms, 5 running 7.6 → 7.3 ms.
  `teams` (the hand-off alone) p50 0.11–0.18 → 0.14–0.17 ms.
- `--probe 1`, three pairs of ~1,060 calls a method: `list_history` p99 idle 17.7/11.9/17.9 →
  13.4/13.6/15.9 ms, 5 running 18.3/14.1/17.4 → 15.2/16.4/14.3 ms; `list_agents` p99 idle
  8.9/8.5/8.4 → 7.7/6.9/6.8 ms.
- What the extra `list_history` time under `--probe 6` is not: lock waits (futex below base), the
  hand-off (~30 µs), thread starts (36 a run against base's 77), the arena count (base with twelve
  keeps its memory and faults), page faults (a 4 MB trim threshold cut them sixfold, p99 unchanged).
  Keeping idle threads 120 s, or giving each busy connection a thread of its own, made it worse.
- 100 more subscribed connections: threads 71 → 271 before, 42 → 42 after; PSS 219 → 66 KB a
  connection, 83.0 → 66.5 MB once they closed.

## The coordinator parks its connections too

The coordinator runs on a Raspberry Pi, so a thread per linked worker, client, channel and call
(`coordinator worker`, `coordinator client`, `coordinator fleet`, `coordinator call`) is what
it spent most memory on as a fleet grew. It now uses the worker's park and conduit
(`crates/base/src/{park,conduit}.rs`): clients wait in `coord-poll-cli`, the channels workers
open in `coord-poll-fleet` (`base::link::Calls`), links in `coord-poll-link`, each on its socket
and its wake fd. Three pools: `coord-link` serves links and reads the channels, `coord-cli`
clients, and `coord-call`, capped at 64, the channels' calls, so calls stuck on one worker hold
up no other worker nor any client. A link's loop is `base::link::Driver`, a pass at a time: its
socket never blocks, lines queued on a quiet link go out on the poller, and every link ticks on
one 500 ms clock, so a round of ticks wakes one thread. Its own app and ntfy relays keep a thread
each (`coord-relay`). `tests/coordinator_bench.py --workers 3 --clients 20 --idle 60 --calls 40`,
three interleaved pairs, base → after:

- Threads 30 → 13 (21 clients and 3 links held one each); 16 `list_workers` at once grow
  `coord-cli` for 10 s.
- `list_workers` (a fan-out to 3 workers) median 24.0–26.0 → 13.0–13.8 ms; a worker's `live`
  read through the coordinator 31.6–33.9 → 18.9–20.0 ms: a link no longer waits out a 5 ms read
  timeout after each message. 16 at once 19.4–21.1 → 10.7–13.9 ms.
- Idle CPU 0.07–0.10 → 0.08–0.10% of a core; RssAnon 5.7–5.8 → 5.9 MB.
- CPU under the calls 0.27–0.34 → 0.37–0.41 s (~200 µs a fan-out call on this PC): a link's
  event wakes the poller, then a pool thread, and a channel's call a thread of the call pool,
  where each woke its own thread once.
- The worker, on the moved park and conduit, is unchanged: `tests/server_bench.py --probe 6`,
  three interleaved pairs, idle CPU 19.4–23.2 → 20.0–22.7% of a core, `list_agents` p50
  1.6–2.0 → 1.6–1.9 ms, `list_history` p50 8.2–10.2 → 8.7–9.9 ms, anon PSS 48.5–54.1 →
  47.8–53.5 MB.
- The coordinator builds for `aarch64-unknown-linux-gnu` (`cargo zigbuild`), and checks for
  `aarch64-apple-darwin`.

## Allocate less on hot paths

The worker uses twelve glibc arenas, every other process four (`few_arenas`, `WORKER_ARENAS`,
`ARENAS`): enough that threads serving control calls at once rarely share a malloc lock, few
enough that per-thread arenas don't bloat RSS. Four arenas, under `server_bench.py --history 1100
--processes 1500 --claude-records 12 --live-mix --listers 10 --probe 6`: ~220,000 futex waits a
second on the worker's arena locks (`__lll_lock_wait_private` under malloc and free); eight:
~12,000–20,000. Two interleaved pairs, 120 s windows, 5 running: worker CPU 52.5/60.3 → 42.5/42.0%
of a core, `list_history` p99 34.6/40.6 → 20.4/17.9 ms, `list_agents` p99 4.7/5.9 → 3.9/3.2 ms,
worker PSS 96.4/101.5 → 100.4/99.9 MB, the whole tree's (worker and plugins) 146.2/151.2 →
150.9/149.9 MB. The plugins at eight: PSS 49.8/49.7 → 50.5/50.0 MB, CPU unchanged (the app plugin
1.1%), so they keep four.
Lighter (`--probe 1`): CPU 31.6 → 27.4%, `list_history` p99 33.6 → 14.8 ms, worker PSS 82.9 → 89.0 MB.
Sixteen arenas saved ~1.5 points more for +18 MB; glibc's default (8 per core) +12 MB. jemalloc,
preloaded, cut CPU to ~41% but cost +40 MB tuned (+350 MB untuned), and tcmalloc +28 MB for less:
no allocator swap. Still, a thread that allocates in a tight loop makes others sharing its arena
wait (#349): reuse buffers in loops; avoid building large intermediate collections per call.

The worker's sampling allocator (`src/worker/heap.rs`, `Sampled`) sits on every allocation and
free. Its fast path touches one thread-local counter per allocation and one bit of an 8 KB filter
per free; all else waits for a sample. Alloc+free of small blocks, one thread: glibc 3.8 ns,
sampled 6.3 → 5.1 ns (8 threads: 0.64 ns, 1.14 → 0.92 ns).

- History listings read the clock once per listing (it was once per journal, 6% of a busy
  connection's time), filter entries before copying them, and match a conversation key
  without building one per entry (`Entry::is_conversation`); a reused scan's panes and the
  deletion listing are shared (`Arc`), not copied per call. Bench, `--readers 30` beside the
  app: `list_history` 15.9 → 8.6 ms; control connections 6.3 → 4.0% of a core with agents
  running, 3.1 → 1.6% idle; the worker 10.6 → 8.2%.
- What the kit hands Swift in hundreds of small records crosses packed in one buffer that
  `Pack` reads, not as UniFFI records, whose every field is a checked read of its own: a reply's
  Markdown is a run per change of style, seven fields each. On a Mac, release build: a one-line
  message 8.1 → 1.2 µs, a 5.5 KB reply 402 → 63 µs, of which the parser is 0.8 and 39
  (`crates/kit/src/ffi_markdown.rs`).
- The iPhone read its kept chats one after another before its first screen. It reads them on every
  core, takes a loaded list as it is rather than sorting it into a second one, gives it its room at
  once, and reads the cards' JSON with `JSON.parse`. 45,000 messages in 116 chats, on a Mac:
  500 → 225 ms and 642 → 585 MB; in the simulator the list appears after 2.07 → 1.73 s.

## Read through the coordinator only what another worker changed

A linked worker's listing holds every other worker's entries, read through the coordinator.
The fleet's answer to a listing is kept until another worker's event of that listing, or 10 s
(`src/worker/fleet.rs`, `KEPT`); a read caused by this worker's own change reuses it. A scan
publishes `agents` for this worker's own change only: another worker's came as its own event,
and echoing it back made that worker ask again. The list order reads its own and the fleet's
listings apart, once a burst pauses (200 ms, or 2 s at most). `tests/list_order_burst.py`, two
linked workers, 20 status writes and history changes a second for 10 s:

- Status writes on one worker: relayed `list_agents` 10.7 → 0.8 a second; list order recomputes
  1.3 → 0.5, its relayed history reads 1.2 → 0.4.
- A client reading `list_agents`, `list_history` and `overview` after each of its worker's own
  changes, 58 reads each: 58 → 1 relayed asks of each.

## Agents go to the coordinator as they change

A worker tells the coordinator the agents that changed, at most every 500 ms, and the coordinator
answers the others from its copies (`base::link::agents`, `coordinator/agents.rs`). Most `agents`
events of a worker change nothing in its list: of 793 looks in 5 minutes at 21 live agents, 3 found
an entry changed. Two linked workers in one process, 50 agents of 1.4 KB on one with 6 events and
0.1 changes a second, the other's list read after each event, 60 s, both links:

- To the coordinator 20.7 MB → 20 KB, from it 22.0 MB → 436 KB: the whole list for each change, to
  a worker that reads it.

## After a restart, read and send only what is lacking

The app plugin keeps messages in memory only, so a restart loses every chat's history. It reads
back the chats an app opens, running agents', and the exited ones unread or active in the last day
(`crates/chat-router/src/histories.rs`), one read a worker and four in all; then the rest, one each
2 s while nothing else is read, of which it keeps and sends the newest message alone. A worker out
of reach is asked at most every 5 s, then less often. An app is not sent what its `known` says it
holds. 1,400 chats, 40 of them running, 10 unread and 5 active lately, 7 of 400 messages; debug
build, the plugin in a process of its own, the first 45 s (`measures_a_restart`):

- An app that is up to date: the list shows after 1.43 → 0.22 s; 5,856 messages → 0;
  161 → 108 KB after the snapshot, of which most says that a chat was read; 164 → 75 transcripts
  read; CPU 5.9 → 5.4 s, peak memory 98 → 86 MB.
- One a message behind in each chat: the open chat's newest message after 4.07 → 0.37 s; 5,872
  messages → 75.
- The rest take 45 min at their pace, 23 s of CPU and 0.5 MB sent in all.

## Keep JSON as text

A `serde_json::Value` object costs a 640-byte B-tree leaf however small it is. Plugin pages kept
as values took 6.66 MB live; kept as text, 0.74 MB (`crates/plugins/src/ui.rs`). The app plugin
kept two parsed copies per open page; now it keeps text and a hash per node: RSS 48.0 → 25.7 MB,
CPU 2.67 → 1.11% (`tests/app_pages_bench.py`). Parse what you read, keep what you pass along as
text.

- A whole `list_history` (~245 KB after fleet and people merges) was rebuilt as values and
  serialized on every call. A connection keeps the text it sent for 2 s while no listing event,
  state change, or scan says otherwise (`Control::read_wire`), and lets it go once idle a minute:
  subscribed, 4 reads/s, 6.2–8.6 → 0.8–1.1 ms a call, worker 4.8–5.5 → 2.7–3.2% of a core idle
  (`server_bench --history-readers 4`).

## Keep little per connection

Twelve arenas made the live worker's anonymous memory 60 → 110–125 MB (11 arena heaps of 3–13 MB;
it settles there, trims each minute drop it ~30 MB and it is back within seconds). The heap in use
did not grow: each arena keeps the holes around what it holds, and what a connection keeps after a
history listing left the most: its reply buffer grown to the listing (~390 KB), the listing's text
(~250 KB, `read_wire`), and its handles' copies of every entry. Now the reply buffer shrinks back
past 16 KiB, the next answer starting at the last one's length (`conduit::Reply`), the text goes
once the connection idles a minute, and the handles share the listing's entries (`Arc<Entry>`).
Three interleaved runs each, `server_bench
--history 1100 --processes 1500 --claude-records 12 --live-mix --listers 10 --readers 30
--history-readers 4 --probe 6 --futex --seconds 120 --settle 90`, worker before the change (four
arenas) / with twelve / after:

- Anon PSS with 5 running, mean of each second: 66.3/63.1/64.6 / 76.1/75.5/77.5 /
  61.5/61.7/60.0 MB; 90 s after the load: 47.8/53.9/46.4 / 49.5/45.4/48.8 / 35.9/35.5/32.9 MB;
  heap in use 21.8–23.9 / 25.5–28.2 / 20.7–21.5 MB.
- Against twelve arenas: worker CPU idle 19.9–25.6 / 19.8–22.4%, with 5 running 30.3–33.1 /
  28.5–30.0%; futex calls 0.17–0.24 / 0.12–0.23 M a window; `list_history` p99 12.2–15.4 /
  11.6–13.2 ms (four arenas: 62–65%, 16–28 M, 37.5–39.0 ms).
- 60 more connections that list agents and history once (`--connections 60
  --connections-history`): 915–948 / 1173–1240 / 661–734 KB each; idle past a minute 851–888 /
  730–1062 / 100–486 KB; worker PSS once they closed 99.7–101.6 / 108.9–133.2 / 56.7–101.2 MB.
- Tried: eight arenas held 5–10 MB less than twelve and made 1.4–1.5 M futex calls a window,
  `list_history` p99 13–19 ms; four, 15 MB less and 7–10 M, 24–38 ms. Mapping the worker's blocks from 64 KiB on their own saved
  another 6 MB and cost 3 points of idle CPU (page faults).
- Trimming every 5 s instead of 60 s (`watchdog::TRIM`, ~0.6 ms a trim): the nightly load
  (`--history 1100 --processes 1500 --claude-records 12 --seconds 60`), anon PSS mean of each
  second idle 33.5–36.5 → 24.1–24.2 MB, 5 running 31.9–35.4 → 27.0–28.0 MB; the load above, idle
  56.2–59.8 → 53.2–55.9, 5 running 61.2–66.1 → 58.6–60.4, 90 s after it 36.0–36.6 → 30.1–30.9 MB;
  worker CPU and `list_history` p99 unchanged (16.4–17.3% idle, 23–27 ms).

## Spawn and connect less

- Each machine's link ran `docker exec` (~38 MB RSS a process); it now talks to the engine's
  API socket.
- Coordinator relays ran as 11 helper processes (~115 MB RSS); they now run in the worker.
- Harness plugins start only when their program is on `PATH`.
- Each harness or terminal call connected to its plugin anew: a connect, a peer check, a
  `/proc` read and a thread in the plugin. Calls now take a kept connection
  (`vendetta_protocol_rt::idle`, at most 4 kept 20 s), and every control connection's terminals of
  one tmux server share one inventory (`crates/terminal/src/client.rs`, `shared_inventory`),
  rediscovered once a second without a new hello while a kept connection stands. Bench
  (`--readers 30`, owner's flags): connects 204 → 0 a minute idle; `idle_agent_status` 4 → 0
  connects and 7.6 → 4.6 ms; the harness plugin 1.45 → 0.93% of a core with agents running.
- A control peer's start time is read once as it connects; every privileged check read
  `/proc/PID/stat` again to look the peer up among supervised plugins.
- An idle check ran two tmux clients, one for the pane's input revision and one for its
  viewers; one terminal call (`input_activity`) now asks both in one tmux command queue: 2 → 1
  per `idle_agent_status`, 3.1 → 1.8 ms, the terminal plugin 3.2 → 2.0% of a core idle under
  `--readers 30`. `server_bench --counts` counts tmux clients per idle minute and per read.

## Measuring

- `tests/server_bench.py` runs an owned worker under load: control-method timings, the app's
  snapshot and reconnects, the worker tree's CPU and PSS idle and with agents running, thread
  CPU, and app frames. Flags that match the owner's host: `--history 1100 --processes 1500
  --claude-records 12` (`--claude-beat` sets the helpers' rewrite interval), `--seconds 240`
  or more for CPU windows. `--strace THREAD` counts a thread's syscalls; `--perf THREAD`
  samples it (itest build). Compare a base build with a change in the same load, interleaved.
- The worker logs `Load over N s: …` once a minute while any count moved: list order
  recomputes and reads, calls asked of and answered for the fleet, per method and a second,
  and the 12 busiest control methods served, by the plugin or program that asked.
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
  one GitHub issue per call, phase or kit benchmark. `--counts` gives per-request syscall counts (`/proc` stat opens,
  stats, history stats), which barely move between machines; prefer adding a count to a timing.
  Change a baseline on purpose: download the run's `perf-results` artifact, run
  `python3 tests/perf/nightly.py --compare perf-results.json --update-baseline`, and commit
  it with the change that moves the cost and the reason.
