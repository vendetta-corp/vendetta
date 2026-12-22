# Vendetta websites

The public site (vendetta.sh), the docs (docs.vendetta.sh), their films, and the launch
plan. How to work here: [AGENTS.md](AGENTS.md). Layout: [CONTRACT.md](CONTRACT.md).

| Path | What |
| --- | --- |
| `site/` | vendetta.sh: Astro, Cloudflare Pages project `vendetta-site` |
| `docs/` | docs.vendetta.sh: Astro Starlight, project `vendetta-docs`; synced pages come from the repository's `docs/` |
| `media/` | Capture scripts, the Remotion films, media manifests |
| `shared/` | Tokens, logo, fonts both sites use |
| `plan/`, `wireframes/` | The plans |
| `scripts/media.mjs`, `media.lock.json` | Media kept in R2 |

## The plan

| File | Covers |
| --- | --- |
| [plan/positioning.md](plan/positioning.md) | What it is, the headline, the four audiences, voice, banned wording, claims that need proof |
| [plan/features.md](plan/features.md) | Every feature, tiered for marketing, with what the read of the code found |
| [plan/use-cases.md](plan/use-cases.md) | Developer, founder, friends, family: cast, beats, and gaps, each played for real before it is filmed |
| [plan/site.md](plan/site.md) | Stack, pages, design direction, landing page structure |
| [plan/design.md](plan/design.md) | Visual spec: colour, type, grid, components, layouts for the landing page and the docs |
| [wireframes/](wireframes/) | Landing page, docs, and use case page as HTML in the real type and colours, with renders |
| [plan/copy.md](plan/copy.md) | Draft copy for every page, microcopy, repository strings |
| [plan/media.md](plan/media.md) | Capture and Remotion pipeline, every film, clip, and still |
| [plan/readme.md](plan/readme.md) | Changes to the product README |
| [plan/docs.md](plan/docs.md) | Documentation for people using it, running it, and building on it |
| [plan/release.md](plan/release.md) | What must be true before the repository is public; launch order |
| [plan/work.md](plan/work.md) | Stages, agents, risks, the launch set |

## Decided

| Topic | Decision |
| --- | --- |
| Headline | "Remote control for the agents on your computer" |
| Domain | vendetta.sh |
| iPhone app | Public TestFlight link at launch |
| Approvals | Required by default for agents Vendetta starts on the host; the product's default changes. Agents in a sandbox don't ask: the sandbox is the boundary |
| Install | From source, for the technical person who administers it |

## Open decisions

| Decision | Recommendation |
| --- | --- |
| How a self-hoster's server sends pushes to the TestFlight app | A small push relay at vendetta.sh |
| GitHub organisation and a name check | Before any film is rendered with the wordmark |
| Sharing the host's provider login with people | Read the provider's terms first; guides lead with each person's own account |
| Outside contributions | Choose a contributor agreement or decline for now, before going public |
| First version number | 0.9, public beta |
| Voice-over on the launch film | The owner's voice, or silent with captions |
| Where issues live | GitHub |

## Build status (2026-11-17)

Built from these plans; see [CONTRACT.md](CONTRACT.md) for the layout.

| Part | Where | State |
| --- | --- | --- |
| Marketing site, 19 pages | `site/` | Deployed to Cloudflare Pages |
| Docs, 64 pages | `docs/` | Deployed to Cloudflare Pages |
| Captures: web, terminal, iPhone (Mac Simulator; isim for clips) | `media/capture/`, `site/public/media/` (videos in R2) | Re-run commands in `media/README.md` |
| Films, ten | `media/films/` | `bun run render` |
| What the product really does, against the plan | [plan/gaps.md](plan/gaps.md) | Open |

Missing media: dictation, a custom HUD section, lock screen, Live Activity, share
sheet, Telegram. Product branches made for capture, unmerged:
`site-ios` (app mock world; `site-ios-mac` has it on a newer main for the Mac Simulator).

## Media

Media files are never committed: videos, audio, and archives at any size, and any file
over 500 KiB, except generated files with their own ceiling in
`tests/fixtures/file_limits.mjs`. They live in the public R2 bucket `vendetta-media`
(`https://pub-39b62cfd4b3c411c846b86fd9b30b2f1.r2.dev`), stored by content as
`sha256/HASH.EXT`. `media.lock.json` names each file's path here and its hash, and
`.gitignore` keeps the files out of git. `tests/large_files.mjs` fails on a tracked file
over the limit.

Pages still serve the videos from `vendetta.sh/media/`: the site's build downloads them
from R2 into `site/public/media/` first, so `check-media.mjs` checks real files.

| Command (from `website/`) | Does |
| --- | --- |
| `node scripts/media.mjs pull [PREFIX...]` | Downloads what is missing or changed, e.g. `pull media/` before rendering films |
| `node scripts/media.mjs push` | Uploads new and changed media and updates the lock; commit `media.lock.json` and `.gitignore`. `--prune` drops entries whose files you deleted |
| `node scripts/media.mjs check --remote` | The lock matches the files here, nothing tracked is media, and the bucket holds every file |

`push` uses `site/`'s wrangler, logged in to account `263cc969cab9502c13d0b787b23829d2`.
Encode videos as H.264 with `-preset slower -crf 23 -tune animation -movflags +faststart`,
which is visually the same as the captures (VMAF 96 or more). The videos as first captured,
before that re-encode, are archived in the bucket under `originals/site/public/media/`.

## Deploying

Both sites are Cloudflare Pages projects with direct upload: build, then upload `dist/`.
Each push to main that changes them, or a website run started by hand on main, deploys both from GitHub CI (`.github/workflows/website.yml`,
job `deploy`, with the `CLOUDFLARE_API_TOKEN` and `CLOUDFLARE_ACCOUNT_ID` Actions secrets).
Production branch `main`; any other `--branch` makes a preview at
`BRANCH.vendetta-site.pages.dev` or `BRANCH.vendetta-docs-93c.pages.dev`.

| Site | Project | Address |
| --- | --- | --- |
| `site/` | `vendetta-site` | https://vendetta.sh (www.vendetta.sh redirects), https://vendetta-site.pages.dev |
| `docs/` | `vendetta-docs` | https://docs.vendetta.sh, https://vendetta-docs-93c.pages.dev |

To deploy by hand, log in once with `bunx wrangler login`; the account holding the zone is `263cc969cab9502c13d0b787b23829d2`.

```sh
export CLOUDFLARE_ACCOUNT_ID=263cc969cab9502c13d0b787b23829d2
cd website/site && bun run build && bunx wrangler pages deploy dist --project-name vendetta-site --branch main
cd ../docs && bun run build && ../site/node_modules/.bin/wrangler pages deploy dist --project-name vendetta-docs --branch main
```

The docs build syncs pages from the repository's `docs/`; commit the synced changes it makes.
DNS for vendetta.sh is on Cloudflare: `@` and `www` are CNAMEs to
`vendetta-site.pages.dev`, `docs` to `vendetta-docs-93c.pages.dev`, and a redirect rule
sends www to the apex.
