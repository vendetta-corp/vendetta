# Media

Real captures of the product on invented demo worlds. Files go to `site/public/media/`,
one manifest per asset to `media/manifest/`. Rules and slugs: [CONTRACT.md](../CONTRACT.md).

## Re-run

| Surface | Command |
| --- | --- |
| Web stills | `bun media/capture/web/stills.ts [part of a slug]` |
| Web clips, desktop and phone width | `bun media/capture/web/clips.ts [slug ...]` |
| What the worlds' agents send (a screenshot, a rough cut, a sound) | `bun media/capture/web/assets.ts` |
| Web stills at phone size, the phone takes of desktop captures | `bun media/capture/web/phone.ts [part of a slug]` |
| Secrets, forges, and the model switcher, desktop and phone | `bun media/capture/web/latest.ts [part of a slug]` |
| Terminal stills and clips | `python3 media/capture/terminal/run.py [--only slug,slug]` |
| Films | `cd media/films && bun install && bun run render [slug ...]` |
| Promo | `cd media/films && bun install && bun promo/render.ts` |

A rehearsal at 1x, to look before recording: `bun media/capture/web/try.ts WORLD ROUTE desk|phone|WxH OUT.png 'await page…'`.

## Web

The scripts start the product's own mock (`web/mock/server.ts`) with one of `media/worlds/`
and its dev server, drive the client with Playwright in the system's Chrome, and stop both.

- The product checkout with `MOCK_WORLD` support: branch `site-media`, by default the worktree
  `~/projects/vendetta-wt/site-media` (`VENDETTA_WEB` names its `web/` folder). It needs
  `bun install --frozen-lockfile --ignore-scripts` and the kit built (`sh scripts/kit.sh`,
  or `src/kit/wasm` copied from a checkout at the same commit).
- `latest.ts` needs the mock of the current product: the worktree `~/projects/vendetta-wt/site-media2`
  (branch `site-media2`: main with the two capture commits), named with `VENDETTA_WEB`.
- Ports 8851 (mock) and 5251 (dev server); `MEDIA_MOCK_PORT` and `MEDIA_WEB_PORT` change them,
  so two runs can go at once.
- Chrome shows the client at `workstation.example.ts.net:8743`, mapped to the dev server.
- Clips are frame-exact: the page's clock is paused and stepped 1/30 s a frame, CSS animations
  with it, one screenshot per frame, encoded with ffmpeg to stay under 2.4 MB. The pointer is
  an element the script moves.
- Each desktop clip and still is shot twice: focused (the window without its sidebar, or a
  920 px window) so text reads at the width the site shows it, and the full 1440×900 window.
  `SLUG` and `SLUG-full` for clips, `screen-browser`, and `still-overview`; `SLUG-focus` and
  `SLUG` for the other stills. Phone-width clips end in `-web`.
- `media/out/web/` (not committed) holds the frames, a contact sheet per clip in `sheets/`
  to look at before publishing, and every text the frames showed in `text/`. A run fails
  when that text holds a real name, host, path, or a test fixture's name.

## Phone takes

Under 760 px the site shows a capture made at phone size, never a desktop one scaled down.
A desktop capture's manifest names its phone take in `phone` (CONTRACT.md); the field is
written by hand and the capture scripts keep it. `phone.ts` holds a still of the web client
at 390×844 @3x for each desktop capture with no clip or native capture at that size; add a
take there, run it, then name it in the desktop manifest. `DRAFT=DIR` shoots at 1x into DIR
to look first. `run.py` shoots the terminal's phone takes at a phone-sized grid, as
`SLUG-phone`.

## Worlds

`media/worlds/*.ts`, loaded by the mock through `MOCK_WORLD`: `dev` (Mara; atlas-api,
atlas-web, infra), `company` (Ilya; northwind), `friends` (Dessi, Tom, Rui; trail-maps),
`family` (Peter, Ani; groceries), `video` (Lena; launch-film). A world arranges chats,
schedules, tasks, people, and changes, and names its scripted moments as beats
(`POST /beat/NAME` on the mock), which the clip scripts call.

## Terminal

`run.py` builds an owned tmux server, worker, and state directory with fixture agents,
captures ANSI frames, and draws them on an exact cell grid in headless Chrome.

- `~/.local/bin/vendetta` and its plugins (`VENDETTA_BIN`); the product checkout, read only,
  for `tests/owned_worker.py` (`VENDETTA_REPO`).
- `node_modules` with `playwright` and `@fontsource/jetbrains-mono` (`CAPTURE_NODE_MODULES`,
  by default the worktree's `web/node_modules`), the Symbols Nerd Font, tmux, ffmpeg, and
  Python 3 with Pillow.
- Scratch in `CAPTURE_SCRATCH` (default `~/.cache/vendetta-site-capture/terminal`).

## Films

`media/films` is a Remotion project. `bun run render` stages the captures and `shared/fonts`,
renders every film in `src/films.ts`, and writes `site/public/media/<slug>.mp4`, its poster,
`<slug>.onscreen.srt` when it has captions, and its manifest. `--draft` renders half size into
`out/` and publishes nothing; `sh sheet.sh FILE.mp4 OUT.jpg` makes a contact sheet to look at.

- A film is a list of shots: captures by slug, where each clip starts, how long, the caption.
  Only device frames, captions, the wordmark, cuts, and slow pushes are drawn.
- Films name captures by exact slug. Phone shots use the iPhone app's takes (plain slugs); a
  `-web` take stays where the native one is another conversation than the film's story, stops
  short of the beat, or does not exist. `src/films.ts` says which and why.
- In a wide film a phone stands whole at the left with the caption beside it and one part of
  its screen again, larger (`detail`). A desktop or terminal capture spans the frame and shows
  the part of its height that `focus` names.
- Clips that films cut to the frame carry `marks` in their manifest (seconds of `asked`,
  `tapped`, `answered`), written by the capture scripts, so a re-capture moves the cuts with it.
- The hero, `one-conversation`, and the tour's opening use four takes of one moment: the rate
  limiting agent asks and is answered. `chooser-question` and `agent-question` (terminal),
  `question-arrives` (iPhone), and `question-elsewhere` (web, world `dev-hero`) say the same words.
- Rendering runs at `nice 15`, two frames at a time (`FILMS_CONCURRENCY`), and waits while the
  load is above 24 (`FILMS_MAX_LOAD`).

## Promo

`media/films/promo` is the launch promo, a second entry point of the same Remotion project.
`bun promo/render.ts` stages its captures, textures, and audio, renders two masters from one
timeline, and writes `site/public/media/promo.mp4` (with music), `promo-nomusic.mp4` (sounds
only), `promo.jpg`, `promo.onscreen.srt`, and `media/manifest/promo.json`. `--draft` renders
half size into `out/`; `--prepare` only stages.

- `brief.md`, `spec.md`, `storyboard.md`: what it must show, the look, the shots on the beat grid.
- `capture.ts`: the web textures, card cutouts, backplate, and `layout.json` (`bun media/films/promo/capture.ts`; same mock and ports as the web captures).
- `analysis/`: the music's beat grid and, after a render, how far each cut is from its beat.
- `audio/SOURCES.md`: every sound's source and licence. The music is downloaded at render time.
- `src/timeline.ts` holds the beats, shots, and every on-screen text; `src/shots/` one file per shot; `src/sound.tsx` the sounds, pinned to the shots' cues.
- `node promo/qa.mjs shot-NAME 0-200:8` renders frames of one shot and a contact sheet.
- Rendering runs at `nice 15`, one frame at a time (`FILMS_CONCURRENCY`).
