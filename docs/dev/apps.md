# Apps

The app transport (`plugins/app/src/app*.rs`), app media, the web client, and the iOS app. Their rules: `crates/chat-router/AGENTS.md`. Generated `web/src/kit/wire.ts` and `Wire.swift` come from `crates/app-wire/src/lib.rs`: edit that.

## Files

- iOS builds, CI signing and TestFlight, and the protocol's shape for clients: `docs/dev/apps-ios-build.md`.
- Live Activities: `plugins/app/src/live_activity.rs`, `app/live.rs`, `ios/Widgets`, VendettaKit's `LiveActivity`; files and rules: `docs/dev/plans/live-activities.md`.
- `plugins/app/src/app*.rs`, `app/`, `app_server/`, and `apns.rs`: the app transport, its paired-device store, loopback WebSocket server, and push; `docs/app-protocol.md` is its contract. `app_web.rs` serves the built web client on the same port. `web_push.rs` is Web Push for browsers beside APNs, and `web/public/sw.js` the web client's service worker that shows it. A linked worker's app passes its read markers on to the coordinator's, whose pushes set the badge (`coordinator-apps.md`, "Relay").
- `web/`: the React web client with the iOS app's features; `src/kit` holds its protocol state and parsers, `mock/server.ts` a scripted endpoint for development and its Playwright tests: its fixtures and state in `mock/world.ts`, frames and the event log in `mock/engine.ts`, and each area's requests in their own file (`agents`, `chat`, `questions`, `schedules`, `pages`, `sharing`, `people` (answered from `fixtures/kit/people_overview.json`, as iOS's mock), `providers`, `forges`, `apps` (the marketplace's pages, with the official gym log from `marketplace/`), `marks`, `secrets`, `projects` (records, places, `project_set`, checkouts), `hosts` (`projects runtimes`, each worker's made hosts and their jobs, in the sharing world)); `ui/plugin/Forward.tsx`, `kit/forward.ts`: `{copy}`, `forward`, `draft`. The iOS mock's apps (`MockApps.swift`, on with `MUX_APPS`): the Apps page, an app in use
with the official gym log (`MockAppPages.swift`, generated from `marketplace/gym-log`), its
watch and `page_state`; `ios/scripts/isim-apps.sh` drives them in isim.
- Command mode: [Apps: command mode](apps-command.md). The share extension and Home Screen pins: [Apps: extensions and pins](apps-extensions.md).
- Worker fallback: `connect.rs`, `session.ts`, `Session.swift`. The kit's `Endpoints` takes each snapshot's and welcome's `workers` (`workers`) and `self_worker` (`serving`); `worker_unreachable` then reads a chat read-only on a worker pairing too, `unreachable_note` is its composer note, and `has_workers` is false on a worker pairing. `names.rs`: `worker_icon(os, icon)` (the icon to draw), `worker_icons()` (the built-in set), `worker_icon_valid`, from `vendetta_app_wire::workers`, which the coordinator checks too.
- Voice mode: iOS `App/Sources/Model/VoiceMode.swift` (`VoiceTurn`, which replies to read) and `VoiceListener.swift` (on-device `SFSpeechRecognizer` turn-taking); web `web/src/model/speech.ts` (`VoiceTurn`, `VoiceMode`) and `vadListener.ts` with `vad.ts` (Silero VAD, `web/src/model/vad/`, on onnxruntime-web's wasm, loaded when voice mode starts). Both read the chat after every frame, never the order frames come in. Web tests: `voiceMode.test.ts`, `vad.test.ts` (the model on `web/src/test/audio`), `e2e/voice-mode.spec.ts` (those recordings as the microphone).
- Voice calls (docs/app-protocol.md, Voice conversation): web `web/src/model/voice/` (`call.ts`, the provider-neutral call; `elevenlabs.ts`, the `elevenlabs-websocket` transport and its nudges), `ui/Voice.tsx`, `mock/voice.ts`; iOS `VoiceCall.swift`, `VoiceCallElevenLabs.swift` (own WebSocket client), `VoiceCallAudio.swift`, `Views/VoiceCallViews.swift`, `MockVoiceCall.swift` (`MUX_VOICE_CONVERSATION`), `ios/scripts/isim-voice-call.sh`.
- `ios/`: the SwiftUI iOS app (`App/`), its share extension (`Share/`), and `Packages/VendettaKit`, its protocol state; `.forgejo/workflows/ios.yml` tests and builds it on the Mac runner for pushes that touch it.
- A chat's state: `app_server/watchers.rs`'s `watch_states` lists agents on each `agents` event and shows their states at once (`set_live_states`), before the router's saved rename, whose fsyncs can take seconds. `VENDETTA_ROUTER_TRACE=MS` logs router ticks over MS by phase and call; `tests/server_bench.py --dir` times state changes on a real disk.
- `crates/app-wire`: the wire types, free of the server, so the kit and the plugin share them.
- `crates/kit`: client logic both apps share, in Rust, with iOS's behaviour where the apps differed. It builds to WebAssembly for the web (`web/scripts/kit.sh`, loaded by `web/src/kit/rust.ts`) and to a static library with UniFFI Swift bindings for VendettaKit (`ios/scripts/kit.sh`). It holds the apps' models of messages and chats (read from the wire as iOS read them, with previews, timers, and origins), what an open chat draws of them (`rows.rs`, the engines' `rows`: the window of its newest rows, each running turn's responses, albums, question threads, folded responses, the running turn's status and working row, and interrupt marks), people, jobs, sandboxes, and shares as both apps word them, token counts and spans of time, subtitles (WebVTT, length hints, cue marks and their checks), project files and cron timings in words, schedules and their runs as read from the scheduler, task labels and order, RFC 3339 instants, the chat list (projects, teams at any depth, a project's page with its teams together, pins, its search, Simple mode's newest chats), what a page's viewer shows of the agent's replies, speakable text, search folding, mentions, slash commands, the keymap (`keymap.rs`: actions, default keys, the binding grammar, the owner's overrides), Markdown blocks and replies without their tool-call lines, plugin pages' patches and filters (`ui.rs`, [Plugin UI](plugin-ui.md)), approval cards (a permission dialog's folded command or edit, how it ended, and its run), a new agent's start as its chat shows it (`start.rs`), project colour names, marks, names (the worker's too, through `vendetta-protocol`), where an agent runs (`place.rs`, the chooser's too), and providers; each app keeps its own function names and calls the kit behind them. Calendar days and times in named zones stay in each app: the kit carries no time-zone database. The chat state is the kit's engine (`chat.rs`): frames that carry chat state go to it, and each call reports which chats, topics, and messages changed; frames that carry none (results, blobs, tasks, people) pass through for the app to read. A snapshot holds each chat's 20 newest messages: the engine fills its gaps (`Effect::Older`); apps call `load_older` at a chat's top. On iOS, `ChatState` is a copy of the one `ChatEngine` the app owns: it takes each report in place (changed messages arrive packed, `ffi_chat::Pack`), a copy that changes on its own copies the engine first, and `AppModel` changes its state only in place and brings up to date the feeds of what the report names. On the web, `src/kit/chatState.ts` keeps each `ChatState` with the engine that made it (`crates/kit/src/wasm_chat.rs`, reports as JSON in the web's shapes): every change returns a new state with only what the report names replaced, and an engine changes only from the newest state it made, so tests and the store never apply twice to one state. The people, shares, and jobs lists stay in TypeScript (`withLists`). The engine saves and loads itself (`savedMeta`, `savedChat`; on the web `saveState`, each chat saved again only once its list changed). `cargo run --release -p vendetta-kit --example chat_bench -- SNAPSHOT.json` and VendettaKit's `EngineBenchmarkTests` time it. `fixtures/kit/*.json` hold its cases, which `cargo test -p vendetta-kit` replays. After changing its exported API, run `ios/scripts/kit.sh bindings` and commit `KitFFI.swift` and `VendettaKitFFI.h`. Per-touch stroke math skips UniFFI's buffers through plain C calls: `crates/kit/src/ffi_c.rs`, declared by hand in `VendettaKitC.h`; change both together.
- Harness logos: the SVGs in each provider crate's `logo/`, blobs `fetch` returns (docs/app-protocol.md "Harnesses"), fetched by content-named ID, dark one in dark mode. iOS draws the PNG (`ProviderIcon` in `Quiet.swift`), fetched when first drawn (`HarnessLogos` in `AgentsModel.swift`), the web the SVG as an `<img>` from a blob URL (`ProviderIcon` in `web/src/ui/common.tsx`); no logo, an unknown id, or one loading shows the generic `cpu` icon. Names, efforts, and offers come from the harness list too. Sources: Claude https://claude.ai/favicon.svg, #D97757. Codex: OpenAI's mark, https://openai.com/brand (path: Simple Icons, CC0). OMP: https://github.com/can1357/oh-my-pi/blob/main/assets/icon.svg (MIT). OpenCode: https://opencode.ai/favicon-v3.svg without its tile (MIT). Their owners' trademarks, shown only to name the harness: never redraw them.
- A new agent's Login row and what a place denies (docs/dev/plans/placement-rules.md): the kit's `logins::row`, `logins::models`, and `placement::verdict`; on the web `src/kit/placement.ts` and `src/ui/loginPick.ts`, used by `NewChat.tsx`'s Login chip and `NewAgentDialog.tsx`'s Login row.
- A new agent's chat, opened at once on Create: its files, rules, and test are in `docs/dev/plans/new-agent-chat.md`.
- A chat's `managers`: the teams watcher's placement, else its agent's listing (`BoundChat::managers`, and `create_for` for a chat the router opens), else an unbound start's `managed_by`; a new member never shows top-level first (#322).
- `crates/media` and the router's `photo_cache.rs`: validated image bytes and private bounded input files;
  `crates/media/src/video.rs`, video and audio links and the MP4/QuickTime probe;
  `audio.rs`, the M4A, MP3, WAV, and FLAC probe.
- `plugins/app/src/app_server/page_state.rs`: live page state (docs/app-protocol.md, Pages): the
  pages each connection follows (16 at most), one thread that watches the pages folder with
  inotify only while some page is followed (elsewhere, the followed files' times each second),
  and `page_state` frames to followers, never to the connection whose save it was.
- `plugins/app/src/app/convert.rs`: reply videos converted off the router thread, one at a
  time; each follows its reply, which never waits.
- `plugins/app/src/media_store.rs`, `app_media.rs`, and the router's `marks.rs`: the app's kept photos, videos, and audio by
  content hash, their byte-range URLs, and the owner's marks: checks, the prompt block, and reading it back.

## Validation

Integration tests here run at Deploy, not in the gate; run one by hand when you change it.

App transport, media, jobs, sandbox, resume, and mute changes also run their integration
tests: [Apps: transport tests](apps-transport-tests.md).
On a Mac, `cargo test` runs every test in one process: a test's switch (a stand-in
converter, a polled folder) is its thread's or its fixture's, never the process's, and a test
that waits on frames runs under a whole-test limit (`page_state.rs`'s `limited`).

Web client changes run `bun run check`, `bun run test`, and `bun run e2e` in `web/`;
each first builds the kit to WebAssembly, which needs the `wasm32-unknown-unknown` target and
`wasm-bindgen` at the version `crates/kit/Cargo.toml` pins (binaryen's `wasm-opt` shrinks it
when on `PATH` or in `WASM_OPT`). `bun run test` includes the DOM tests (`src/**/*.test.tsx`):
the whole app in happy-dom against a mock of each file's own (`src/test/dom.ts`, `openApp` in
`src/test/app.tsx`), about a second each. What a screen shows and does goes there; a spec in
`e2e/` is for what needs a real browser: layout, scrolling, animation, media, the clipboard,
touch. The end-to-end tests drive the dev server against the mock
endpoint with system Chrome. `E2E_THROTTLE=6` slows each page's CPU six times, as a loaded
host does, to bring out timing flakes. Specs wait for the link with `online` (`e2e/helpers.ts`),
bounded by `VENDETTA_TEST_LINK_MS` (30 s), which it adds to the test's limit. Without
`web/node_modules` every script, and `tests/slot` for a web check, fails at once. A whole
`bun run e2e` stops, failing, after `VENDETTA_TEST_E2E_MS` (90 min); failed tests' folders
are copied to `web/test-results-failed/TIME/`, so a rerun keeps them.
iOS changes run `ios/scripts/kit-test.sh`, and app changes `ios/scripts/linux-check.sh` and its
`--isim` VendettaTests: what they build, what they need, and how tests are chosen are in
[iOS checks](apps-ios-checks.md).
