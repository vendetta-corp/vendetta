# Apps

The app transport (`plugins/app`), app media, the web app (`web/`), and the iOS app (`ios/`). Routing and delivery rules: `crates/chat-router/AGENTS.md`. See [iOS checks](apps-ios-checks.md), [iOS builds and CI](apps-ios-build.md), [command mode](apps-command.md), [extensions and pins](apps-extensions.md), [transport tests](apps-transport-tests.md), [web e2e impact](web-impact.md). Live Activities: `docs/dev/plans/live-activities.md`; a new agent's chat: `docs/dev/plans/new-agent-chat.md`.

## Rules

### Wire and kit

- `docs/app-protocol.md` is the transport's contract. The server does the work (titles, menus, responses, links, speakable text, history order, mentions); clients only render.
- Wire types are Rust in `crates/app-wire/src/lib.rs`; `web/src/kit/wire.ts` and `Wire.swift` are generated from it: edit the Rust. `fixtures/app/` holds server-built frame sequences both clients replay.
- Client logic both apps share goes in `crates/kit` (WebAssembly for web via `web/scripts/kit.sh`, UniFFI for VendettaKit via `ios/scripts/kit.sh`), with iOS's behaviour where the apps differed. Each app keeps its own function names and calls the kit behind them. Calendar days and named time zones stay in each app: the kit has no time-zone database. People, shares, and jobs lists stay in TypeScript on web (`withLists`). iOS never calls the kit while drawing: it reads a page, layout, or list once when its state changes and keeps the result; a reader run on every chat row (a page card's title, its pin) stays in Swift, and a VendettaKit test replays the kit's fixture against it.
- What a chat row, a team strip and a project header show come from the kit (`chat_row.rs`; declared agents' rows from `declared.rs`). iOS works them out in bulk in the model when what they show changes (`ChatFeed.look`, `TreeSection.teams`, `AppModel.summaries`, `AppModel.placed`); rows read them ready and never call the kit.
- `crates/list-order`: the list order and its client views (`fixtures/list-order/`), wrapped by the kit's `chat_list.rs`.
- The kit's chat engine (`chat.rs`) takes frames carrying chat state and reports which chats, topics, and messages changed; others pass through. Snapshots hold 20 messages per chat; apps call `load_older` at a chat's top, and as one that draws no message opens.
- iOS: `ChatState` is a copy of the one `ChatEngine` the app owns and takes each report in place; a copy that changes on its own copies the engine first. `AppModel` changes its state only in place.
- Web (`src/kit/chatState.ts`): each change returns a new state replacing only what the report names; an engine changes only from the newest state it made, which is the one `AppStore.state` reads. A frame that fails at some step costs that step alone (`AppStore.handle`); a failure is said by its frame, step and error's name, never its message, which may quote a chat.
- After changing the kit's exported API, doc comments too, run `ios/scripts/kit.sh bindings` and commit what it writes (the gate's `kit.sh check`). `crates/kit/src/ffi_c.rs` is declared by hand in `VendettaKitC.h`: change both together.
- Web takes plain `ws://` to loopback always; iOS only when a DEBUG build allows it.
- Message row looks (`row_look.rs`, using each app's calendar day starts via `row_look::day_of`), work views (`transcript.rs`), and chat bars (`plan_bar.rs`, `queued.rs`, `question.rs`) are decided in the kit; apps draw them and never decide per row.
- `fixtures/kit/*.json` are the kit's cases (`cargo test -p vendetta-kit`). Engine timing: `cargo run --release -p vendetta-kit --example chat_bench -- SNAPSHOT.json`, VendettaKit's `EngineBenchmarkTests`. Markdown timing: `--example markdown_bench`, `web/e2e/markdown-perf.spec.ts`, `MarkdownRowTests`.

### Server

- `app_server/watchers.rs`'s `watch_states` shows agents' states at once on each `agents` event, before the router's saved rename (its fsyncs can take seconds). `VENDETTA_ROUTER_TRACE=MS` logs router ticks over MS; `tests/server_bench.py --dir` times state changes on a real disk.
- A chat's `managers`: the teams watcher's placement, else its agent's listing, else an unbound start's `managed_by`; a new member never shows top-level first.
- `page_state`: at most 16 followed pages per connection; inotify only while some page is followed; frames never go to the connection whose save it was.
- Reply videos convert off the router thread, one at a time; a reply never waits for its conversion.
- Foreground presence (`presence {foreground, topic?}`) expires on the server after 90 s unless renewed; active clients renew every 60 s. Web counts as foreground only while visible, focused, and active within 2 min (pointer, key, or scroll), reporting immediately on `visibilitychange`, `focus`, `blur`, and `pagehide`. iOS reports foreground only in `.active` (`.inactive`, `.background`, and locked screen report `false`).
- No app leaves its server by itself: the owner chooses (`Computers.swift`, `servers.ts`), and nothing written for one server goes to another. Which workers are out of reach is the kit's `connect.rs`. What the web keeps of one server goes through `readHere`, `writeHere`, `openStore`, a write that must last through `keeping`. Worker icons are validated in `vendetta_app_wire::workers`, which the coordinator checks too.

### Clients

- Voice decisions live in the kit's `voice/`; each app keeps only audio and runs the kit's actions in order. Voice mode reads the chat after every frame, never relying on frame order.
- iOS chats are a `UICollectionView` (`Views/ChatList.swift`) that measures its own rows and redraws a row only when its `ChatView.RowLook` changes; `ChatScrollTests` hold its scrolling.
- Common chat rows (text, Markdown, owner prompts, working lines, cards, Progress) are drawn by UIKit in `Views/ChatBubble.swift`, laid out once for measuring and drawing; the rest stay SwiftUI (`MessageRow`). A look change to a row both draw goes in both, checked side by side in light and dark.
- While a chat covers the home list (`AppModel.homeCovered`) the list holds still; home views never read `model.state`.
- Harness logos are the SVGs in each provider crate's `logo/`, fetched as blobs; missing or loading shows the generic `cpu` icon. Trademarks, shown only to name the harness: never redraw them. Sources: Claude claude.ai/favicon.svg (#D97757); Codex OpenAI's mark (path: Simple Icons, CC0); OMP oh-my-pi `assets/icon.svg` (MIT); OpenCode opencode.ai/favicon-v3.svg without its tile (MIT).
- Web mock: `web/mock/server.ts`, state in `mock/world.ts`, one file per request area. iOS mock knobs are `MUX_*` environment variables.

## Behavior to preserve

- "The move should be in the dropdown where the host is shown with a confirmation after a different host is selected. Showing other agents on that host is useless so just change this to changing hosts." (owner, 2026-12-29): on web and iOS, **Details → Host** is the single place to move a chat (checked current computer, greyed unavailable computers with reason under their name, plain text without an arrow where a chat cannot move, confirmation dialog on picking another host, target + status and `Stay on NAME` while waiting/moving); `"Move to another computer…"` stays only in the terminal app's chat menu.
- A reply being written (`reply_text`) flows smoothly per frame via the kit's `pace` (web `PacedMarkdown` on `requestAnimationFrame`, iOS `WritingPacer` on a 60 Hz `CADisplayLink`), redrawing only the writing row, following the bottom smoothly unless scrolled up, draining quickly without jumping when `source` or its row arrives, showing mid-reply `reset` blocks and history immediately, and stopping timers in the background or under Reduce Motion.
## Validation

- On a Mac, `cargo test` runs all tests in one process: a test's switch (stand-in converter, polled folder) belongs to its thread or fixture, never the process; a test waiting on frames runs under a whole-test limit (`page_state.rs`'s `limited`).
- Web: `bun run check`, `bun run test`, `bun run e2e` in `web/`. Setup: [machine-setup.md](machine-setup.md).
- What a screen shows and does goes in the DOM tests (`src/**/*.test.tsx`, happy-dom, `openApp` in `src/test/app.tsx`); `e2e/` only for what needs a real browser: layout, scrolling, animation, media, clipboard, touch.
- e2e specs wait for the link with `online` (`e2e/helpers.ts`), bounded by `VENDETTA_TEST_LINK_MS`. `E2E_THROTTLE=6` slows CPU sixfold to surface timing flakes. A whole run stops after `VENDETTA_TEST_E2E_MS`; failed tests' folders are kept in `web/test-results-failed/TIME/`.
