# vendetta.sh

The marketing site: a static Astro project, deployed to Cloudflare Pages.

## Commands

Run these in `site/`.

| Command | Does |
| --- | --- |
| `bun install` | Installs dependencies |
| `bun run dev` | Dev server on http://localhost:4400 |
| `bun run build` | Downloads the videos from R2, writes sized WebP copies of posters and stills to `public/m/`, builds into `dist/`, prints the missing-media list, and writes the video sizes for `functions/media/` |
| `bun run preview` | Serves `dist/` on http://localhost:4401 |
| `bun run check:media` | Builds, then exits non-zero while any page asks for media that isn't there |
| `bun run og` | Renders the link preview images into `public/og/` (needs Chrome; set `CHROME` to its path) |

## Deploy

See [../README.md](../README.md#deploying).

## Media

Pages ask for captures by slug: `<Media slug="question-buttons" />`. The component reads
`../media/manifest/<slug>.json` at build and draws the frame the manifest names (phone,
browser, terminal, or none). Files live in `public/media/`, which the media agents write;
its videos are kept in R2 and the build downloads them (`../README.md`, "Media").

A slug with no manifest, or whose file is absent, renders nothing. The section lays
itself out without it, and the build lists the slug with the pages that asked for it.

Clips loop muted while in view and pause out of it. Films show controls. With reduced
motion a clip stays on its poster behind a Play button.

Under 760 px a page shows the capture made at phone size, which the desktop one's manifest
names (`phone`), with "Desktop view" under it ([how](../plan/design.md#on-a-phone)).

## Where things are

| Path | Holds |
| --- | --- |
| `src/lib/site.ts` | The GitHub address, `TESTFLIGHT_URL`, `CONTACT_EMAIL`, docs links, navigation |
| `src/data/` | Capabilities, use cases, changelog entries |
| `src/styles/global.css` | The site's type scale, layout, and components, over `shared/look.css` |
| `src/components/` | Media, Take, Path, Code, and the home page's parts |
| `hero/` | The home page's map: `build.py` writes `src/components/hero-map.html` |
| `functions/media/[[path]].ts` | Answers range requests for videos, which Pages alone serves whole; reads `sizes.json`, written by the build |
| `TODO.md` | Copy that waits on a fact or a check |
