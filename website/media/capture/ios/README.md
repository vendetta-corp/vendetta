# iPhone captures

Stills and clips of the iPhone app, shot on the Linux simulator (`isim`) against the app's
in-process mock showing a demo world. They are rehearsal captures: the simulator draws its own
font and its own glyphs in place of SF Symbols. The Mac runner's Simulator is the place for the
final set; the scripts' worlds and shot lists carry over.

## Re-running

```sh
./worlds/make_assets.sh        # voice notes, the teaser video, photos (ffmpeg, espeak-ng, magick)
python3 worlds.py              # writes worlds/*.json
./build.sh --kit               # Rust kit, then the shimmed app copy; plain ./build.sh after app changes
python3 shots.py --all         # every still, dark and light, into ~/.cache/vendetta-site-ios/shots
python3 clip.py question-buttons approval working-line marks-video
python3 publish.py --all       # copies into site/public/media and writes media/manifest/<slug>.json
```

`shots.py NAME --theme dark` shoots one. `shots.py --list` and `clip.py --list` name them.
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
| `shots.py`, `clip.py`, `publish.py` | Stills, clips, and the copy into the site |

## Simulator limits

- Script commands are separated by newlines or `;`, never spaces.
- `drag` over a chat's message list hangs the simulator; worlds are arranged so the wanted
  message is on screen without scrolling.
- `shippingbox`, the container mark, draws as two pieces with one floating over nearby text.
  `scratch_patch.py` swaps it for `shippingbox.fill` in the scratch copy.
- Symbols with no substitute draw as dashed boxes: `checkmark.message`, `checklist`,
  `calendar.badge.clock`, and others the simulator's log names.
