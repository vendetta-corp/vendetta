# Apps: extensions and pins

The share extension and the owner's pinned pages and apps on the phone's and browser's Home Screen ([Apps](apps.md) holds
the area's rules; the contract is docs/app-protocol.md, Home Screen pins).

## Files

- `ios/Share` and VendettaKit's `ShareQueue` library: the share extension never connects to
  Vendetta. It copies shared files into the App Group (`group.` plus the app's bundle ID) with a
  record of the target and caption, and opens `vendetta://share/<id>`; the app takes each share
  by renaming it out of the queue, so one is sent once, and sends a chat's when online
  (`App/Sources/Model/Shares.swift`). The app lists the chats and projects the extension offers
  when it goes to the background. `ShareQueue` is plain Foundation so the extension links no
  Rust kit; its tests are VendettaKit's `ShareQueueTests`.
- Server: `plugins/app/src/app/home.rs` (the list, glances, `home` events), `pins_pages.rs`
  (`page_meta`: the `vendetta-app` and `vendetta-icon` tags), `app_web.rs` `pin_file` (a pin's
  `/pin.webmanifest` and `/pin-icon.svg`, from the link alone). `plugins/apps/src/instances.rs`
  `with_app_meta` writes the tags into an app's page.
- iOS: `App/Sources/Model/HomePinsModel.swift` keeps the `home` list and writes it into the App
  Group for the widget, reloading it; `Views/HomePinViews.swift` holds Add to Home Screen,
  Settings → Home Screen, and `vendetta://pin/PAGE`'s screen, the chat's `PageViewer` with
  `pinned`. `ios/Widgets/HomePinsWidget.swift` is the Pins widget, in the same extension as the
  Live Activities; it reads the file through VendettaKit's `HomePins` (plain Foundation: the
  file, the link, which pins each size shows; tests `HomePinsTests`) and says to open Vendetta
  when it has no App Group. The mock serves `home` from `MUX_HOME`.
- Web: `web/src/ui/HomePins.tsx` (the `/?pin=PAGE` full screen, its manifest, metas, and drawn
  PNG touch icon, and Settings' list), `kit/pages.ts` (parsing, links, head tags). `web/mock/home.ts`
  answers pins and serves `/pin.webmanifest` and `/pin-icon.svg` as `pin_file` makes them:
  change both together. The dev server proxies the two to the mock.

## Validation

The gate runs only fast Rust and unit tests; the integration tests below run at Deploy, and by hand (`tests/slot --integration python3 tests/X.py`) when you change what one checks.

Server: `cargo nextest run -p vendetta-app home_pins page_meta pin_s_manifest` and
`python3 tests/app_transport.py`. iOS: `ios/scripts/kit-test.sh`, `ios/scripts/isim-home-pins.sh`
(isim draws no widgets: the widget is checked by its data tests and a signed build). Web:
`e2e/home-pins.spec.ts`.
