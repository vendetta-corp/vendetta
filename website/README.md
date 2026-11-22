# vendetta-site

The public site, films, and launch plan for [Vendetta](https://github.com/vendetta-corp/vendetta).
Right now this repository holds the plan only.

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
| Approvals | Required by default for agents Vendetta starts on the host; the product's default changes. Agents in containers don't ask: the container is the boundary |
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
| Captures: web, terminal, iPhone (isim) | `media/capture/`, `site/public/media/` | Re-run commands in `media/README.md` |
| Films, ten | `media/films/` | `bun run render` |
| What the product really does, against the plan | [plan/gaps.md](plan/gaps.md) | Open |

Missing media: dictation, a custom HUD section, lock screen, Live Activity, share
sheet, Telegram. Product branches made for capture, unmerged: `site-media` (web mock
worlds), `site-ios` (app mock world).

## Deploying

Both sites are Cloudflare Pages projects with direct upload: build here, upload `dist/`.
Production branch `main`.

| Site | Project | Address |
| --- | --- | --- |
| `site/` | `vendetta-site` | https://vendetta.sh (www.vendetta.sh redirects), https://vendetta-site.pages.dev |
| `docs/` | `vendetta-docs` | https://docs.vendetta.sh, https://vendetta-docs-93c.pages.dev |

Log in once with `bunx wrangler login`; the account holding the zone is `263cc969cab9502c13d0b787b23829d2`.

```sh
export CLOUDFLARE_ACCOUNT_ID=263cc969cab9502c13d0b787b23829d2
cd site && bun run build && bunx wrangler pages deploy dist --project-name vendetta-site --branch main
cd ../docs && bun run build && ../site/node_modules/.bin/wrangler pages deploy dist --project-name vendetta-docs --branch main
```

The docs build syncs pages from `../vendetta`; commit the synced changes it makes.
The waitlist KV namespace `WAITLIST` (`fbe9e2743f49456f9623827a1e06ff98`) is bound in
`site/wrangler.toml`. DNS for vendetta.sh is on Cloudflare: `@` and `www` are CNAMEs to
`vendetta-site.pages.dev`, `docs` to `vendetta-docs-93c.pages.dev`, and a redirect rule
sends www to the apex.
