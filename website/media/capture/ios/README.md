# iPhone captures

Stills of the iPhone app against the app's in-process mock showing a demo world. The published
stills are shot on the Mac's Simulator (`mac/`), which draws the app as an iPhone does: its fonts,
SF Symbols, keyboard, and pages. The Linux simulator (`isim`) runs the same shot lists as
rehearsal captures and still makes the clips.

## Re-running on a Mac

```sh
python3 worlds.py              # writes worlds/*.json
python3 mac/mac.py build --kit # Rust kit, then the scratch app and its UI tests; plain build after app changes
python3 shots.py --all         # every still, dark and light, into ~/.cache/vendetta-site-ios/shots
python3 publish.py --all --still  # stills into site/public/media, media/manifest, docs/images, and the README's
```

On macOS `shots.py` plays each script through `mac/CaptureTests.swift`, an XCUITest copied into the
scratch app, on a simulator of its own ("Vendetta Capture", an iPhone 17 Pro, US English, status bar
at 9:41). It needs Xcode, `xcodegen`, ImageMagick and `pngquant` (`publish.py` cuts each still to the
screen's rounded corners and quantizes it under the 500 KiB a tracked file may have), and `worlds/assets` (`node scripts/media.mjs pull
media/` in `website/`, or `make_assets.sh` where ffmpeg has `drawtext`). The app comes from the worktree
`~/projects/vendetta-wt/site-ios` (`WT`) on `site-ios-mac`: `site-ios`'s mock world on today's main, with
`MUX_BASE` and a world's `people_overview` for the People pages. `scratch_patch.py --no-swaps`
keeps every SF Symbol: the swaps below are for isim alone. Besides isim's commands a script may use
`tapbutton LABEL` (a menu item, which has no identifier) and `tree` (prints the screen's elements).

## Re-running on Linux (isim)

```sh
./worlds/make_assets.sh        # voice notes, the teaser video, photos (ffmpeg, espeak-ng, magick)
python3 worlds.py              # writes worlds/*.json
./build.sh --kit               # Rust kit, then the shimmed app copy; plain ./build.sh after app changes
python3 shots.py --all         # every still, dark and light, into ~/.cache/vendetta-site-ios/shots
python3 clip.py NAME...        # clips, into ~/.cache/vendetta-site-ios/clips (clip.py --list)
python3 publish.py --all       # copies into site/public/media and writes media/manifest/<slug>.json
```

`shots.py NAME --theme dark` shoots one; `shots.py --list` names them. `commit.sh "message" SLUG...` commits
this folder and those slugs' files, nothing else.
Look at every capture before publishing it; `publish.py` holds the alt text.

## What it needs

- `isim` 0.30 and the owner's tools in `~/.local/share/vendetta-ios/tools` (shim, kit build).
- The product worktree `~/projects/vendetta-wt/site-ios` (branch `site-ios`), which adds
  `MUX_WORLD` to the app's mock: a JSON file whose chats, messages, people, pages, and media
  replace the test fixtures'. `worlds.py` documents the format by example.
- Everything is written under `~/.cache/vendetta-site-ios` (`S`) and the worktree's `target/isim`.
  No `tests/slot` lock is taken and no shared simulator data is used.

Every run waits until the load is under 24 and 10 GB is available, then runs at `nice 15`
under a `MemoryMax=8G` scope, one simulator at a time.

## Files

| File | What |
| --- | --- |
| `env.sh` | Paths, the load guard, the capped runner |
| `build.sh` | Kit and app build for the simulator |
| `scratch_patch.py` | Capture-only changes to the scratch copy, each working around a simulator drawing fault |
| `run.sh`, `live.sh` | One scripted run; a simulator that stays up for trying things |
| `worlds.py`, `worlds/` | The demo worlds and their media |
| `shots.py`, `clip.py` with `clips.py`, `publish.py` | Stills, clips, and the copy into the site |
| `fps.sh` | How fast the simulator saves screenshots |

## Symbol substitutions

The simulator has no glyph for these SF Symbols and draws a dashed box. `scratch_patch.py` swaps each,
in the scratch copy only, for the nearest symbol the simulator draws. A capture shows the right-hand
glyph where the phone shows the left-hand one. (`CAPTURE_SYMBOLS=a,b,c MUX_LIVE_GALLERY=quiet` lists
symbols on screen, to try others.)

| In the app | In captures | Where |
| --- | --- | --- |
| `gobackward.15`, `goforward.15` | `arrow.counterclockwise`, `arrow.clockwise` | Listen bar, video player: skip back and forward |
| `backward.frame.fill`, `forward.frame.fill` | `chevron.left`, `chevron.right` | Video player and marks editor: frame steps |
| `captions.bubble`, `captions.bubble.fill` | `text.bubble` | Captions switch |
| `checkmark.message` | `envelope.open` | Mark all as read |
| `checklist` | `list.bullet` | Tasks |
| `calendar.badge.clock` | `calendar` | Schedules, a schedule's prompt |
| `arrow.triangle.branch` | `doc.on.doc` | Changes, in the dock |
| `shippingbox`, `shippingbox.fill` | `server.rack` | Container mark (drawn, as is `archivebox`, but in two pieces, one floating over text) |
| `hand.point.up.left`, `plus.viewfinder`, `rectangle.dashed` | `square.on.square`, `plus`, `square` | Marks editor's tools |
| `apple.terminal` | `terminal` | Terminal view, an agent's prompt |
| `plus.bubble` | `bubble.left` | New Agent Here |
| `doc.text.magnifyingglass` | `doc.text` | Open in Reader |
| `gauge.with.dots.needle.50percent` | `chart.bar` | Usage and context |
| `rectangle.expand.vertical` | `arrow.up.left.and.arrow.down.right` | In-between responses |
| `person.2.badge.gearshape` | `person.2` | Managers |
| `circle.lefthalf.filled` | `sun.max` | Appearance |
| `platter.filled.bottom.iphone` | `iphone` | Live Activities setting |
| `list.bullet.indent` | `list.bullet` | Tree layout, tool calls |
| `chevron.left.forwardslash.chevron.right` | `terminal` | Composer: code |
| `text.quote` | `text.bubble` | Composer: quote |
| `curlybraces` | `text.alignleft` | Composer: code block |

Other capture-only changes in `scratch_patch.py`: a new mark's note is set from `CAPTURE_NOTES` instead of
typed, `CAPTURE_DRAFT` fills the new chat composer, and `CAPTURE_NO_KEYBOARD=1` keeps it unfocused. The
simulator's keyboard lies over the screen and nothing dismisses it.

## Clips

`fps.sh SCALE EXT` measures back-to-back screenshots: about 100 a second at 1x (402 x 874), 28 at 2x,
13 at 3x; the file is a PNG whatever its extension, and tmpfs is no faster than disk. A `wait` between
screenshots costs far more than the screenshot. `clip.py` takes one 3x screenshot at each state of an
interaction, with animations off, and joins them at 30 fps with 150 ms cross-fades (`clips.py` holds
the scripts). A clip shows true states in order, not the app's own motion.

- `tapid` finds no `option-1`: the simulator's view tree lacks the first option's identifier (it has
  `option-2`, `option-3`). An identifier with a space (`approval-Allow once`) is not found either. Both
  are tapped by place.
- The simulator draws an orange ring where a haptic fires, for about a second. Wait three seconds
  after an event before a screenshot.
- A toast draws under the Dynamic Island, clipped. The worlds' steps send none.

## Simulator limits

- Script commands are separated by newlines or `;`, never spaces.
- `drag` over a chat's message list hangs the simulator; worlds are arranged so the wanted
  message is on screen without scrolling.
- Pages do not draw: this install has no web engine (`isim-webkit`), and the notice it shows in
  their place names a home path. No still of an open page is published.
