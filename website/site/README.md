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

The form posts to `/api/waitlist` (`functions/api/waitlist.ts`), which stores each
address in the KV namespace bound as `WAITLIST`: the key is the address, the value the
time it was sent. Read them with `bunx wrangler kv key list --binding WAITLIST`.

To try the function locally: `bunx wrangler pages dev dist --kv WAITLIST`.

## Media

Pages ask for captures by slug: `<Media slug="question-buttons" />`. The component reads
`../media/manifest/<slug>.json` at build and draws the frame the manifest names (phone,
browser, terminal, or none). Files live in `public/media/`, which the media agents write;
its videos are kept in R2 and the build downloads them (`../README.md`, "Media").

A slug with no manifest, or whose file is absent, renders nothing. The section lays
itself out without it, and the build lists the slug with the pages that asked for it.

Clips loop muted while in view and pause out of it. Films show controls. With reduced
motion a clip stays on its poster behind a Play button.

On a phone, a browser or terminal capture wider than 1.3:1 is drawn 728 px wide and pans
inside its frame. The hero film shows its right half there, so keep the phone and its
card in the right half of that film.

On `/features` and `/tour`, and in the landing page's cards on a phone, a phone clip
shows the top 300 to 340 px of the phone. Shoot those with the action in the upper half,
or with `"frame": "none"`. Of two window clips in one row of landing cards, the narrow
one shows its left two thirds.

## Where things are

| Path | Holds |
| --- | --- |
| `src/lib/site.ts` | The GitHub address, `TESTFLIGHT_URL`, `CONTACT_EMAIL`, docs links, navigation |
| `src/data/` | Use cases, features, FAQ, changelog entries |
| `src/styles/global.css` | The site's type scale, layout, and components, over `shared/product-tokens.css` |
| `src/components/` | Media, Split, Path, Code, and the drawn diagrams |
| `functions/api/waitlist.ts` | The waitlist Pages Function |
| `functions/media/[[path]].ts` | Answers range requests for videos, which Pages alone serves whole; reads `sizes.json`, written by the build |
| `TODO.md` | Copy that waits on a fact or a check |

`GITHUB_STARS=1 bun run build` fetches the repository's star count for the nav. Leave
it off until the repository is public.
