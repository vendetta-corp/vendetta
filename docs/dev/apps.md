# Apps

The app transport (`plugins/app/src/app*.rs`), app media, the web client, and the iOS app. Their rules: `crates/chat-router/AGENTS.md`. Generated `web/src/kit/wire.ts` and `Wire.swift` come from `crates/app-wire/src/lib.rs`: read and edit that.

## Files

- Live Activities: `plugins/app/src/live_activity.rs`, `app/live.rs`, `ios/Widgets`, VendettaKit's `LiveActivity`; their files and rules are in `docs/dev/plans/live-activities.md`.
- `plugins/app/src/app*.rs`, `app/`, `app_server/`, and `apns.rs`: the native app transport, its paired-device store, loopback WebSocket server, and push; `docs/app-protocol.md` is its contract. `app_web.rs` serves the built web client on the same port. `web_push.rs` is Web Push for browsers beside APNs, and `web/public/sw.js` the web client's service worker that shows it.
- `web/`: the React web client with the iOS app's features; `src/kit` holds its protocol state and parsers, `mock/server.ts` a scripted endpoint for development and its Playwright tests: its fixtures and state in `mock/world.ts`, frames and the event log in `mock/engine.ts`, and each area's requests in their own file (`agents`, `chat`, `questions`, `schedules`, `pages`, `sharing`, `providers`, `forges`, `marks`, `secrets`); `ui/plugin/Forward.tsx`, `kit/forward.ts`: `{copy}`, `forward`, `draft`.
- `ios/`: the SwiftUI iOS app (`App/`), its share extension (`Share/`), and `Packages/VendettaKit`, its protocol state; `.forgejo/workflows/ios.yml` tests and builds it on the Mac runner for pushes that touch it.
- `ios/Share` and VendettaKit's `ShareQueue` library: the share extension never connects to
  Vendetta. It copies shared files into the App Group (`group.` plus the app's bundle ID) with a
  record of the target and caption, and opens `vendetta://share/<id>`; the app takes each share
  by renaming it out of the queue, so one is sent once, and sends a chat's when online
  (`App/Sources/Model/Shares.swift`). The app lists the chats and projects the extension offers
  when it goes to the background. `ShareQueue` is plain Foundation so the extension links no
  Rust kit; its tests are VendettaKit's `ShareQueueTests`.
- `crates/app-wire`: the wire types, free of the server, so the kit and the plugin share them.
- `crates/kit`: client logic both apps share, in Rust, with iOS's behaviour where the apps differed. It builds to WebAssembly for the web (`web/scripts/kit.sh`, loaded by `web/src/kit/rust.ts`) and to a static library with UniFFI Swift bindings for VendettaKit (`ios/scripts/kit.sh`). It holds the apps' models of messages and chats (read from the wire as iOS read them, with previews, timers, and origins), what an open chat draws of them (`rows.rs`, the engines' `rows`: the window of its newest rows, each running turn's responses, albums, question threads, folded responses, the running turn's status and working row, and interrupt marks), people, jobs, machines, and shares as both apps word them, token counts and spans of time, subtitles (WebVTT, length hints, cue marks and their checks), project files and cron timings in words, schedules and their runs as read from the scheduler, task labels and order, RFC 3339 instants, the chat list (projects, teams at any depth, a project's page with its teams together, pins, its search, Simple mode's newest chats), what a page's viewer shows of the agent's replies, speakable text, search folding, mentions, slash commands, Markdown blocks and replies without their tool-call lines, plugin pages' patches and filters (`ui.rs`, [Plugin UI](plugin-ui.md)), approval cards (a permission dialog's folded command or edit, how it ended, and its run), a new agent's start as its chat shows it (`start.rs`), project colour names, marks, names (the worker's too, through `vendetta-protocol`), and providers; each app keeps its own function names and calls the kit behind them. Calendar days and times in named zones stay in each app: the kit carries no time-zone database. The chat state is the kit's engine (`chat.rs`): frames that carry chat state go to it, and each call reports which chats, topics, and messages changed; frames that carry none (results, blobs, tasks, people) pass through for the app to read. A snapshot holds each chat's 20 newest messages: the engine fills its gaps (`Effect::Older`); apps call `load_older` at a chat's top. On iOS, `ChatState` is a copy of the one `ChatEngine` the app owns: it takes each report in place (changed messages arrive packed, `ffi_chat::Pack`), a copy that changes on its own copies the engine first, and `AppModel` changes its state only in place and brings up to date the feeds of what the report names. On the web, `src/kit/chatState.ts` keeps each `ChatState` with the engine that made it (`crates/kit/src/wasm_chat.rs`, reports as JSON in the web's shapes): every change returns a new state with only what the report names replaced, and an engine changes only from the newest state it made, so tests and the store never apply twice to one state. The people, shares, and jobs lists stay in TypeScript (`withLists`). The engine saves and loads itself (`savedMeta`, `savedChat`; on the web `saveState`, each chat saved again only once its list changed). `cargo run --release -p vendetta-kit --example chat_bench -- SNAPSHOT.json` and VendettaKit's `EngineBenchmarkTests` time it. `fixtures/kit/*.json` hold its cases, which `cargo test -p vendetta-kit` replays. After changing its exported API, run `ios/scripts/kit.sh bindings` and commit `KitFFI.swift` and `VendettaKitFFI.h`. Per-touch stroke math skips UniFFI's buffers through plain C calls: `crates/kit/src/ffi_c.rs`, declared by hand in `VendettaKitC.h`; change both together.
- Harness logos: the SVGs in each provider crate's `logo/`, blobs `fetch` returns (docs/app-protocol.md "Harnesses"), fetched by content-named ID, dark one in dark mode. iOS draws the PNG (`ProviderIcon` in `Quiet.swift`), fetched when first drawn (`HarnessLogos` in `AgentsModel.swift`), the web the SVG as an `<img>` from a blob URL (`ProviderIcon` in `web/src/ui/common.tsx`); no logo, an unknown id, or one loading shows the generic `cpu` icon. Names, efforts, and offers come from the harness list too. Sources: Claude https://claude.ai/favicon.svg, #D97757. Codex: OpenAI's mark, https://openai.com/brand (path: Simple Icons, CC0). Gemini: https://www.gstatic.com/lamda/images/gemini_sparkle_v002_d4735304ff6292a690345.svg. OMP: https://github.com/can1357/oh-my-pi/blob/main/assets/icon.svg (MIT). OpenCode: https://opencode.ai/favicon-v3.svg without its tile (MIT). Aider: https://github.com/Aider-AI/aider/blob/main/aider/website/assets/icons/safari-pinned-tab.svg (Apache-2.0). Their owners' trademarks, shown only to name the harness: never redraw them.
- A new agent's chat, opened at once on Create: its files, rules, and test are in `docs/dev/plans/new-agent-chat.md`.
- `crates/media` and the router's `photo_cache.rs`: validated image bytes and private bounded input files;
  `crates/media/src/video.rs`, video and audio links and the MP4/QuickTime probe;
  `audio.rs`, the M4A, MP3, WAV, and FLAC probe.
- `plugins/app/src/media_store.rs`, `app_media.rs`, and the router's `marks.rs`: the app's kept photos, videos, and audio by
  content hash, their byte-range URLs, and the owner's marks: checks, the prompt block, and reading it back.

## Validation

App transport changes also run `python3 tests/app_transport.py`, which pairs with and
talks to the real plugin's loopback endpoint on owned state.
Changes to an app's `agents create` with photos or voice also run
`python3 tests/app_create_attachments.py`, which has an owned worker and the real plugin start a
fixture agent with a captioned photo and checks the agent gets both, and that refused
attachments start nothing.
Live Activity changes also run `python3 tests/app_live_activity.py`, which pairs with the real
plugin against a stand-in worker and a stand-in APNs on loopback and checks each start, update,
and end push.
Web Push changes also run `python3 tests/web_push.py`, which pairs with the real plugin
against a stand-in worker and a stand-in push service on loopback, and decrypts and checks
each push with WebCrypto in Bun (`tests/web_push_browser.ts`).
App media or marks changes also run `python3 tests/app_media.py`, which has real OMP on
synthetic loopback model traffic link a photo, a video, audio files, and a video's subtitle
tracks, streams their ranges, sends marks and cue suggestions and checks the exact prompt, and
checks the history copies after a restart;
then spoken marks through a stand-in `[plugins.speech.transcription] command`, a failing and a slow clip.
Media serving changes also run `python3 tests/app_media_link.py`, which streams an 8 MiB
owner photo from the real plugin to readers that pause, through a throttling relay that cuts
connections, and in a burst of 20 at once, and checks every byte arrives.
Job changes in messaging also run `python3 tests/app_jobs.py`, which has the real plugin carry a
stand-in worker's just-started `instance_add` to a device, listed and through its events.
Messaging changes for project machines also run `python3 tests/app_machine.py`, which runs
the real plugin against a stand-in worker listing a machine agent. With Docker, also run
`python3 tests/app_machine_live.py`, which pairs a device with an owned worker linking an owned
machine (as `tests/machines.py` builds it) and checks a chat, reply, image, `/photo`, page, and a
refused and a resuming prompt.
Changes to how a message resumes an exited conversation also run `python3 tests/app_resume.py`,
which stops real OMP through the app and sends its chat a message: the exact conversation
resumes in the same chat, the model gets it once, and the reply arrives, on synthetic loopback
model traffic.
Mute or reference changes in messaging also run `python3 tests/app_mute_references.py`,
which mutes real OMP through the CLI, the app, and `/mute`, and checks a long reply's
anchor live and in history, with an isolated model configuration and loopback model.

Web client changes run `bun run check`, `bun run test`, and `bun run e2e` in `web/`;
each first builds the kit to WebAssembly, which needs the `wasm32-unknown-unknown` target and
`wasm-bindgen` at the version `crates/kit/Cargo.toml` pins (binaryen's `wasm-opt` shrinks it
when on `PATH` or in `WASM_OPT`). The end-to-end tests drive the dev server against the mock
endpoint with system Chrome. `E2E_THROTTLE=6` slows each page's CPU six times, as a loaded
machine does, to bring out timing flakes.

`tests/run.py --changed` runs only the e2e specs that ran what changed, from the impact map
`web/e2e/impact.jsonl`: per spec, the declarations of `web/src` and `web/mock` its tests ran
(V8 coverage in Chrome; the mock marks its functions, routes, and request cases under
`mock/impact.ts`), down to a class's members and the functions inside a declaration.
`web/scripts/impact.ts` says how a change is matched; `bun scripts/impact.ts select main` prints
what it picks and why. It runs every spec for config, helpers, the kit, assets, code that runs
as a module loads, and a rule no class narrows; and a spec the map has not recorded at its
current text.
- Specs take `test` from `./helpers`, never `@playwright/test`, or nothing records them
  (`run.py --check` says so).
- `E2E_IMPACT=1 bun run e2e [SPEC...]` (the map's command; `bun run e2e:impact` for all)
  records and updates the entries of the specs that passed: commit the map when it changes.
  It merges by union (`.gitattributes`): duplicate lines for a spec both count.

iOS changes run `ios/scripts/kit-test.sh` on Linux, which builds the kit's Linux library and runs
VendettaKit's `swift test` with the swift.org toolchain in `~/.local/share/swift-toolchains`
(or `IOS_SWIFT`, or `swift` on `PATH`); on a Mac, `ios/scripts/kit.sh apple` first. CI runs the app's tests and builds an unsigned IPA.

App changes (`ios/App`, `ios/Share`, `ios/Widgets`, the kit, the project) also run `ios/scripts/linux-check.sh`, which builds
the unmodified VendettaKit, app, share and widget extensions, and VendettaTests for arm64-apple-ios against Apple's SDK and
links the app, the extensions, and the test bundle; `--isim` then runs VendettaTests in isim
(`scripts/isim-tests.py`): built once, then one test per process under `systemd-run --user --scope
-p MemoryMax=8G`, since isim keeps each AppModel's memory until its process ends; `--isim
VendettaTests/Class/testName` runs only that. It needs, on this machine:
- `~/.local/share/vendetta-ios/xcode/current`: the iPhoneOS SDK, the iPhoneOS platform's XCTest,
  and Xcode's `usr/lib/swift` and `usr/lib/clang`, as the Mac runner's Xcode has them
  (`XCODE_PIECES` names another). Never commit them.
- The swift.org Linux toolchain of the Swift that Xcode ships (`IOS_SWIFT`; Xcode 27.2 is Swift
  6.4.2), LLVM 23's `ld64.lld` (`IOS_LD`), and rustup's `aarch64-apple-ios`.
- For `--isim`: isim and `~/.local/share/vendetta-ios/tools` (`isim_shim.py`, `isim_kit.sh`).

The script differs from Xcode in two ways: iOS 27's `@State` macro has only a macOS plugin, so it
compiles against a copy of SwiftUICore without that macro (State the property wrapper), and asset
catalogs, Info.plist, signing, and the UI tests are not built.
