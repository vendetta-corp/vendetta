# Apps

The app transport (`plugins/app`), app media, the web client (`web/`), and the iOS app (`ios/`). Routing and delivery rules: `crates/chat-router/AGENTS.md`. Beside this file: [iOS checks](apps-ios-checks.md) (also the isim and Xcode-pieces setup), [iOS builds and CI](apps-ios-build.md), [command mode](apps-command.md), [extensions and pins](apps-extensions.md), [transport tests](apps-transport-tests.md), [web e2e impact](web-impact.md). Live Activities: `docs/dev/plans/live-activities.md`; a new agent's chat: `docs/dev/plans/new-agent-chat.md`.

## Rules

### Wire and kit

- `docs/app-protocol.md` is the transport's contract. The server does the work (titles, menus, responses, links, speakable text, history order, mentions); clients only render.
- Wire types are Rust in `crates/app-wire/src/lib.rs`; `web/src/kit/wire.ts` and `Wire.swift` are generated from it: edit the Rust. `fixtures/app/` holds server-built frame sequences both clients replay.
- Client logic both apps share goes in `crates/kit` (WebAssembly for web via `web/scripts/kit.sh`, UniFFI for VendettaKit via `ios/scripts/kit.sh`), with iOS's behaviour where the apps differed. Each app keeps its own function names and calls the kit behind them. Calendar days and named time zones stay in each app: the kit has no time-zone database. People, shares, and jobs lists stay in TypeScript on web (`withLists`). iOS never calls the kit while drawing: it reads a page, layout, or list once when its state changes and keeps the result; a reader run on every chat row (a page card's title, its pin) stays in Swift, and a VendettaKit test replays the kit's fixture against it.
- What a chat row, a team strip and a project header show come from the kit (`chat_row.rs`; declared agents' rows from `declared.rs`). iOS works them out in bulk in the model when what they show changes (`ChatFeed.look`, `TreeSection.teams`, `AppModel.summaries`, `AppModel.placed`); rows read them ready and never call the kit.
- `crates/list-order`: the list order and its client views (`fixtures/list-order/`), wrapped by the kit's `chat_list.rs`.
- The kit's chat engine (`chat.rs`) takes frames carrying chat state and reports which chats, topics, and messages changed; others pass through. Snapshots hold 20 messages per chat; apps call `load_older` at a chat's top, and as one that draws no message opens.
- iOS: `ChatState` is a copy of the one `ChatEngine` the app owns and takes each report in place; a copy that changes on its own copies the engine first. `AppModel` changes its state only in place.
- Web (`src/kit/chatState.ts`): each change returns a new state replacing only what the report names; an engine changes only from the newest state it made, so nothing applies twice to one state.
- After changing the kit's exported API run `ios/scripts/kit.sh bindings` and commit `KitFFI.swift` and `VendettaKitFFI.h`. `crates/kit/src/ffi_c.rs` is declared by hand in `VendettaKitC.h`: change both together.
- The link (`link.rs`), request retries (`requests.rs`) and the endpoint switch (`carry_switch.rs`) hold no socket or timer: each app owns those and asks the kit what to send, wait and keep. Web takes plain `ws://` to loopback always; iOS only when a DEBUG build allows it.
- A chat's rows come with each shown message's look (`row_look.rs`: card, run, day, quote, cut, footer), worked out when its messages change; the apps draw it and never decide it per row. Its days follow the day starts each app's calendar works out for the chat's messages (`row_look::day_of`).
- What a chat shows of the agent's work (view modes, folded tool runs) is `transcript.rs`; the pinned plan, queued cards, answer receipts and numbered question keys are `plan_bar.rs`, `queued.rs`, `question.rs`. Apps draw them and never decide.
- `fixtures/kit/*.json` are the kit's cases (`cargo test -p vendetta-kit`). Engine timing: `cargo run --release -p vendetta-kit --example chat_bench -- SNAPSHOT.json`, VendettaKit's `EngineBenchmarkTests`.

### Server

- `app_server/watchers.rs`'s `watch_states` shows agents' states at once on each `agents` event, before the router's saved rename (its fsyncs can take seconds). `VENDETTA_ROUTER_TRACE=MS` logs router ticks over MS; `tests/server_bench.py --dir` times state changes on a real disk.
- A chat's `managers`: the teams watcher's placement, else its agent's listing, else an unbound start's `managed_by`; a new member never shows top-level first.
- `page_state`: at most 16 followed pages per connection; inotify only while some page is followed; frames never go to the connection whose save it was.
- Reply videos convert off the router thread, one at a time; a reply never waits for its conversion.
- A linked worker's app passes its read markers to the coordinator's, whose pushes set the badge (`coordinator-apps.md`, "Relay").
- Foreground presence (`presence {foreground, topic?}`) expires on the server after 90 s unless renewed; active clients renew every 60 s. Web counts as foreground only while visible, focused, and active within 2 min (pointer, key, or scroll), reporting immediately on `visibilitychange`, `focus`, `blur`, and `pagehide`. iOS reports foreground only in `.active` (`.inactive`, `.background`, and locked screen report `false`).
- Worker fallback: `connect.rs`, `session.ts`, `Session.swift`; worker icons are validated in `vendetta_app_wire::workers`, which the coordinator checks too.

### Clients

- Voice decisions live in the kit's `voice/` (voice mode's turns, read-aloud timeline, call session, nudges, level gate, voice-note limits); each app keeps only audio, turn detection, voice choice and sounds, running the actions the kit returns in order. Voice mode reads the chat after every frame, never relying on frame order.
- iOS chats are a `UICollectionView` (`Views/ChatList.swift`) that measures its own rows and redraws a row only when its `ChatView.RowLook` changes; `ChatScrollTests` hold its scrolling.
- Common chat rows (text, Markdown, owner prompts, working lines, cards, Progress) are drawn by UIKit in `Views/ChatBubble.swift`, laid out once for measuring and drawing; the rest stay SwiftUI (`MessageRow`). A look change to a row both draw goes in both, checked side by side in light and dark.
- While a chat covers the home list (`AppModel.homeCovered`) the list holds still; home views never read `model.state`.
- Harness logos are the SVGs in each provider crate's `logo/`, fetched as blobs; missing or loading shows the generic `cpu` icon. They are their owners' trademarks, shown only to name the harness: never redraw them. Sources: Claude claude.ai/favicon.svg (#D97757); Codex OpenAI's mark (path: Simple Icons, CC0); OMP oh-my-pi `assets/icon.svg` (MIT); OpenCode opencode.ai/favicon-v3.svg without its tile (MIT).
- A run's mark (`RunKind.svg`) comes from a plugin: web draws it only as a CSS mask from a `data:` URL (`RunMark`), never as markup, so nothing in it runs or loads; iOS draws no SVG and tints the PNG beside it (`RunKind.png`), read only at a mark's size. What a new run's place, name and steps say is the kit's (`launch.rs`, `new_agent.rs`, `start.rs`), and names no provider.
- Web mock: `web/mock/server.ts`, state in `mock/world.ts`, one file per request area. iOS mock knobs are `MUX_*` environment variables.

## Validation

- On a Mac, `cargo test` runs all tests in one process: a test's switch (stand-in converter, polled folder) belongs to its thread or fixture, never the process; a test waiting on frames runs under a whole-test limit (`page_state.rs`'s `limited`).
- Web: `bun run check`, `bun run test`, `bun run e2e` in `web/`. Each builds the kit to WebAssembly first, needing the `wasm32-unknown-unknown` target and `wasm-bindgen` at the version `crates/kit/Cargo.toml` pins. Without `web/node_modules` every script fails at once.
- What a screen shows and does goes in the DOM tests (`src/**/*.test.tsx`, happy-dom, `openApp` in `src/test/app.tsx`); `e2e/` only for what needs a real browser: layout, scrolling, animation, media, clipboard, touch.
- e2e specs wait for the link with `online` (`e2e/helpers.ts`), bounded by `VENDETTA_TEST_LINK_MS`. `E2E_THROTTLE=6` slows CPU sixfold to surface timing flakes. A whole run stops after `VENDETTA_TEST_E2E_MS`; failed tests' folders are kept in `web/test-results-failed/TIME/`.
- iOS: [iOS checks](apps-ios-checks.md).
