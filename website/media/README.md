# Media

Real captures of the product on invented demo worlds. Files go to `site/public/media/`,
one manifest per asset to `media/manifest/`. Rules and slugs: [CONTRACT.md](../CONTRACT.md).

## Re-run

| Surface | Command |
| --- | --- |
| Web stills | `bun media/capture/web/stills.ts [part of a slug]` |
| Web clips, desktop and phone width | `bun media/capture/web/clips.ts [slug ...]` |
| What the worlds' agents send (a screenshot, a rough cut, a sound) | `bun media/capture/web/assets.ts` |
| Terminal stills and clips | `python3 media/capture/terminal/run.py [--only slug,slug]` |

A rehearsal at 1x, to look before recording: `bun media/capture/web/try.ts WORLD ROUTE desk|phone|WxH OUT.png 'await page…'`.

## Web

The scripts start the product's own mock (`web/mock/server.ts`) with one of `media/worlds/`
and its dev server, drive the client with Playwright in the system's Chrome, and stop both.

- The product checkout with `MOCK_WORLD` support: branch `site-media`, by default the worktree
  `~/projects/vendetta-wt/site-media` (`VENDETTA_WEB` names its `web/` folder). It needs
  `bun install --frozen-lockfile --ignore-scripts` and the kit built (`sh scripts/kit.sh`,
  or `src/kit/wasm` copied from a checkout at the same commit).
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
