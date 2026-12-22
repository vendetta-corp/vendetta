# iPhone captures

Stills and clips of the iPhone app against the app's in-process mock showing a demo world. The
published ones are shot on the Mac's Simulator (`mac/`), which draws the app as an iPhone does: its
fonts, SF Symbols, keyboard, and pages. The Linux simulator (`isim`) runs the same scripts as
rehearsals, and takes `voice-note`, which needs a microphone.

## Taking them again

On a Mac, the published stills and clips:

```sh
python3 worlds.py              # writes worlds/*.json
python3 mac/mac.py build --kit # Rust kit, then the scratch app and its UI tests; plain build after app changes
python3 shots.py --all         # every still, dark and light, into ~/.cache/vendetta-site-ios/shots
python3 clip.py NAME...        # a clip, into ~/.cache/vendetta-site-ios/clips
python3 publish.py --all --still  # stills into site/public/media, media/manifest, docs/images, and the README's
```

`shots.py` plays each script through `mac/CaptureTests.swift`, an XCUITest added to the scratch app, on
a simulator of its own ("Vendetta Capture", an iPhone 17 Pro, US English, status bar at 9:41). It needs
Xcode, ImageMagick, `pngquant` (`publish.py` cuts each still to the screen's rounded corners
and quantizes it under the 500 KiB a tracked file may have), and `worlds/assets` (`node scripts/media.mjs
pull media/` in `website/`, or `make_assets.sh` where ffmpeg has `drawtext`). `tree` in a script prints the
screen's elements.

On Linux, in isim, any rehearsal and `voice-note` (from the repository's root):

```sh
website/media/capture/ios/worlds/make_assets.sh        # voice notes, the teaser video, photos (ffmpeg, espeak-ng, magick)
python3 website/media/capture/ios/worlds.py
tests/slot --integration website/media/capture/ios/build.sh
DRAFT=/tmp/ios tests/slot --integration python3 website/media/capture/ios/shots.py --all  # 1x, to look at
DRAFT=/tmp/ios tests/slot --integration python3 website/media/capture/ios/clip.py --all   # 1x, with contact sheets
tests/slot --integration python3 website/media/capture/ios/clip.py NAME...   # into ~/.cache/vendetta-site-ios/clips
python3 website/media/capture/ios/publish.py NAME...   # into site/public/media, with media/manifest/NAME.json
```

The app is this checkout's. Its mock shows a demo world with `MUX_WORLD` (`ios/App/Sources/Model/MockDemo.swift`):
a JSON file whose chats, messages, pages, and media replace the test fixtures'; `worlds.py` documents the
format by example. Look at every capture before publishing it; `publish.py` holds the alt text.

isim needs `~/.local/share/vendetta-ios/tools` and its web engine (`docs/dev/apps-ios-checks.md`). Everything
is written under `~/.cache/vendetta-site-ios` (`S`).

## Files

| File | What |
| --- | --- |
| `env.sh`, `build.sh`, `run.sh` | Paths, the app's build for isim, one capped run |
| `scratch_patch.py` | Capture-only changes to the built copy, each working around something isim draws wrong |
| `play.py` | Plays a script in isim, waiting on the screen |
| `worlds.py`, `worlds/` | The demo worlds and their media |
| `shots.py`, `clip.py` with `clips.py`, `publish.py` | Stills, clips, and the copy into the site |
| `mac/` | The Mac Simulator's side of `shots.py` |

## Symbol substitutions

The simulator has no glyph for these SF Symbols and draws a dashed box. `scratch_patch.py` swaps each,
in the scratch copy only, for the nearest symbol the simulator draws. A capture shows the right-hand
glyph where the phone shows the left-hand one. `placeholders.log` lists the symbols a run
found no glyph for.

| In the app | In captures | Where |
| --- | --- | --- |
| `gobackward.15`, `goforward.15` | `arrow.counterclockwise`, `arrow.clockwise` | Listen bar, video player: skip back and forward |
| `backward.frame.fill`, `forward.frame.fill` | `chevron.left`, `chevron.right` | Video player and marks editor: frame steps |
| `captions.bubble`, `captions.bubble.fill` | `text.bubble` | Captions switch |
| `checkmark.message` | `envelope.open` | Mark all as read |
| `checklist` | `list.bullet` | Tasks |
| `calendar.badge.clock` | `calendar` | Schedules, a schedule's prompt |
| `arrow.triangle.branch` | `doc.on.doc` | Changes, in the dock |
| `shippingbox` | `server.rack` | Container mark (drawn, as is `archivebox`, but in two pieces, one floating over text) |
| `hand.point.up.left`, `plus.viewfinder`, `rectangle.dashed` | `square.on.square`, `plus`, `square` | Marks editor's tools |
| `apple.terminal` | `terminal` | Terminal view, an agent's prompt |
| `plus.bubble` | `bubble.left` | New agent here |
| `doc.text.magnifyingglass` | `doc.text` | Open in reader |
| `gauge.with.dots.needle.50percent` | `chart.bar` | Usage and context |
| `person.2.badge.gearshape` | `person.2` | Managers |
| `circle.lefthalf.filled` | `sun.max` | Appearance |
| `platter.filled.bottom.iphone` | `iphone` | Live Activities setting |
| `list.bullet.indent` | `list.bullet` | Tree layout, tool calls |
| `chevron.left.forwardslash.chevron.right` | `terminal` | Composer: code |
| `text.quote` | `text.bubble` | Composer: quote |
| `curlybraces` | `text.alignleft` | Composer: code block |

Other capture-only changes in `scratch_patch.py`: a new mark's note is set from `CAPTURE_NOTES` instead of
typed, and `CAPTURE_NO_KEYBOARD=1` keeps the new chat composer unfocused. The simulator's keyboard lies over
the screen and nothing dismisses it.

## Clips

`clip.py` takes one picture at each state of an interaction, with animations off, and joins them at 30 fps
with 150 ms cross-fades. A clip shows true states in order, not the app's own motion.

- `tapid` finds no `option-1`: isim's view tree lacks the first option's identifier. `tapat` taps an element
  by its text.
- isim draws an orange ring where a haptic fires, for about a second: wait three seconds after an event
  before a picture.
- `drag` over a chat's message list hangs isim: worlds are arranged so the wanted message is on screen
  without scrolling.
