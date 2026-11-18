# Use-case films

A film is one file here that exports a `FilmDef`: a list of shots from `../kit/` on the beat
grid, each with its captures, captions and time maps. `developers.ts` is the worked example.
Every file in this folder that exports a `FilmDef` is found by itself (do not edit
`index.tsx`): it is registered as `<slug>` (1920x1080) and `<slug>-vertical` (1080x1920), and
`render.ts` finds it by its slug. Everyone's renders bundle every film file, so keep yours
compiling (`bunx tsc -p promo/tsconfig.json`) whenever you save it.

## The beat grid

One music bed for every film: 80 beats at 130 BPM, 36.9 s (`kit/grid.ts`; frame of a beat:
`beatF(n)`, a beat is 13.85 frames, a bar is four beats).

| Beats | Music |
| --- | --- |
| 0-16 | Drums come in |
| 16-48 | Full mix |
| 48-52 | A thinner bar |
| 52-64 | Full mix |
| 64-80 | The track's fade (64-68 still nearly full) |

- Shots follow one another: each starts on the beat the one before ends on. Whole beats only.
- The film's length is the last shot's end: whole bars, 56-80 beats (25-40 s). The bed fades
  out over the film's last two seconds, so a film may stop before beat 80.
- Put the big moves on bar lines (a multiple of 4): a flight's landing, the crash zoom, the mark.
  At most two whole-frame impacts per film: a `punch` and the end card's mark are one each.
- `checkFilm` stops the bundle when a film breaks these rules and says why.

## The shots

All beats are beats of the film. Every shot frames itself for the wide and the tall frame;
you give both sizes where a slab has one.

| Kind | What it does | You give |
| --- | --- | --- |
| `fly` | Slabs standing in a dark space; the camera rests on one, flies to the next, pulls out on the way | `stations` (slab, `w`, `tallW`, caption), `land` (a beat per flight), `enter`, `exit`, `title` |
| `title` | A `fly` of one station with the film's title | slab, `w`, `tallW`, `say` |
| `punch` | A slab held wide beside a line, a six-frame crash zoom to a region, a hold, a pull back | slab, `hit` (beat), `region` (fractions of the capture), `tap`, `wide`, `close`, `events` |
| `rail` | Slabs on a rail at three depths; the rail stops per hero, the hero lifts and plays | `heroes` (slab, `w`, `tallW`, `label`, `from`, `rate`), `land` (a beat per hero) |
| `end` | The first screen again, then the VT mark on a beat, "Vendetta", a line, the address | slab, `w`, `tallW`, `mark` (beat), `line`, `caption` |

- Open on the first screen with the title: a `fly` with `enter: "arrive"` and `title`, so the
  camera flies on from it without a cut. Use `title` only when the next shot is another place.
- Close with `end` on the same capture as the opening, in the state the story left it. Leave
  about 2 s before `mark` for the screen and 8 beats or more after it.
- `exit: "whip"` hands over to a shot with `enter: "whip"` (`fly`, `punch`, `end`).
- One kind is the hero once or twice per film. Vary them.
- Title and `punch` lines are set as you break them (`lines`, `sub`): keep a line under
  20 characters. Captions and rail labels wrap by themselves.

## Captures and time

Add each capture to `CAPS` in `kit/captures.tsx` (file, pixel size, seconds, marks). Look at
its frames first: `ffmpeg -i site/public/media/<slug>.mp4 -vf fps=2,scale=480:-2,tile=6x4 -frames:v 1 x.jpg`.

A slab is `{ cap, frame: "phone" | "browser" | "terminal" | "page", crop, tallCrop, at }`.
`crop` picks rows of a tall terminal or web capture. `at` is the capture's second for a frame
of the shot:

- `play(second)`: plays from there at real speed. Use for web and terminal clips.
- `pin(mark, "cueName", { after })`: the capture's moment falls on a cue of the shot, e.g. the
  question appears four beats after the camera lands. Each shot file documents its cues
  (`flyCues`: `enter`, `land0`, `land1`...; `punchCues`: `punch`, `tap`, your `events`; `railCues`; `endCues`).
- A function `(frame, cue) => second` for anything else (see the phone in `developers.ts`).

Native iPhone captures are still states joined by cross-fades. Run
`uv run --with numpy --python 3.11 promo/analysis/dissolves.py public/media/<slug>.mp4` and put
the runs in the capture's `dissolves`; time a state change to happen while the capture is the
hero. On a rail, `from` is the capture's second at the landing: set it about a second before
the change.

## Sound

Each shot brings its sounds (whooshes on flights and slides, the impact on the punch, the rise
and hit on the mark), pinned to its cues at the promo's levels. Add your own with the film's
`sfx` (a buzz when a card arrives). The bed is switched by the `bgm` prop.

## Check frames

One render at a time on this machine; both commands take the lock and wait.

```sh
cd media/films
bun promo/render.ts --film <slug> --prepare                             # stage captures, fonts, audio
nice -n 15 node promo/qa.mjs <slug> 0-276:12 0.5                        # frames and a contact sheet: out/qa/<slug>/
nice -n 15 node promo/qa.mjs <slug>-vertical 0-276:12 0.5
nice -n 15 node promo/qa.mjs <slug> 120,400 1                           # full size, for text sharpness
bunx tsc -p promo/tsconfig.json
```

Keep a run to about 25 frames. The sheet is overwritten by the next run of the same
composition, and its tiles are 480x270: for the tall cut build your own from the frames
(`ffmpeg` with `scale=270:480` and `xstack`, or `tile`). Check every shot in both frames: nothing cut off, no
caption over the part that matters, a state change while the capture is the hero.

## Render

```sh
bun promo/render.ts --film <slug> --draft    # half-size wide with music: out/<slug>.draft.mp4
bun promo/render.ts --film <slug>            # the three finals, posters, .srt, manifests
bun promo/render.ts --film <slug> --only <slug>-vertical
```

Finals go to `site/public/media/`: `<slug>.mp4`, `<slug>-nomusic.mp4`, `<slug>-vertical.mp4`,
the two `.jpg` posters (the frame of the film's `poster` beat), `<slug>.onscreen.srt`; and
`media/manifest/<slug>.json` and `<slug>-vertical.json`.

Stillness, on the draft or a final (frames 15 apart; lists stretches of 1.5 s or more where
nothing moves):

```sh
uv run --with numpy --python 3.11 promo/analysis/still.py out/<slug>.draft.mp4
```

Cuts against the music, after a final:

```sh
bun promo/render.ts --film <slug> --plan
uv run --with librosa --with scipy --python 3.11 promo/analysis/sync.py ../../site/public/media/<slug>.mp4 public out/<slug>.plan.json out/<slug>.sync.json
```
