# Build contract

Everyone building in this repo reads this first. The plans are in `plan/`; this file
fixes the layout, the names, and who owns what, so parallel work joins up.

## Layout and owners

| Path | What | Owner |
| --- | --- | --- |
| `shared/` | `product-tokens.css` (copied from the product's `web/src/styles/tokens.css`, never edited), `logo.svg`, `fonts/` (Plex Sans 400/500, JetBrains Mono 400; latin and cyrillic) | Lead |
| `site/` | Astro project for vendetta.sh (marketing pages) | Site agent |
| `docs/` | Astro Starlight project for docs.vendetta.sh | Docs shell agent; content pages by the docs writers |
| `media/` | Capture scripts, Remotion project, `media/manifest/*.json` | Media agents |
| `site/public/media/` | Final media files, written only by media agents | Media agents |
| `plan/`, `wireframes/` | The plans. Read, don't rewrite. | Lead |

Each agent stages and commits only its own paths (`git add site` …, never `git add -A`),
commits after every meaningful step, and retries if the git index is locked. Don't
push; the lead pushes. Package manager: bun. Node is available.

## Two sites

- `https://vendetta.sh`: `site/`, static Astro, Cloudflare Pages.
- `https://docs.vendetta.sh`: `docs/`, Astro Starlight restyled with `shared/` tokens so
  it looks like the site: same fonts, colours, nav bar, hairlines, radii. Pagefind search.
- Links between them are absolute. Media in docs uses `https://vendetta.sh/media/…`
  through one config value (`MEDIA_BASE`), so local previews can point at the site's
  dev server.
- GitHub links use `https://github.com/vendetta-sh/vendetta` from one constant
  (the org isn't decided). TestFlight link: one constant, `TESTFLIGHT_URL`, empty for now;
  the UI must read correctly while it is empty ("TestFlight link coming").

## Docs paths

Content lives in `docs/src/content/docs/<group>/<slug>.md` with Starlight front matter
(`title`, `description`). Groups: `start`, `guides`, `using`, `running`, `building`,
`reference`. Existing product pages are synced from the repository's own `docs/` (`VENDETTA_REPO`
names another checkout) by `docs/scripts/sync.ts` into the slugs below and are
not edited by hand here. New pages are written in this repo.

| Slug | Source |
| --- | --- |
| start/what-it-is, start/install (synced install.md), start/first-agent, start/connect, start/glossary | new, except install |
| guides/several-agents, guides/leads-and-teams, guides/share-with-a-friend, guides/family-list, guides/invited, guides/review-video, guides/telegram-discord, guides/nightly-job, guides/checklist-page | new |
| using/chooser, using/overview, using/apps, using/projects, using/marketplace, using/messaging, using/hud, using/hud-sections, using/scheduling, using/webhooks, using/tasks, using/changes, using/master, using/agents, using/notifications | synced (chooser.md, overview.md, apps.md, projects.md, marketplace.md, messaging.md, hud.md, hud-sections.md, scheduling.md, webhooks.md, tasks.md, changes.md, master.md, agents.md, notifications.md) |
| using/voice | synced voice.md |
| using/voice-mode, using/marks, using/progress, using/simple-advanced, using/search-keyboard | new |
| running/people, running/sandboxes, running/coordinator, running/project-file, running/configuration, running/terminals, running/plugins | synced (people.md, sandboxes.md, coordinator.md, project-file.md, configuration.md, terminals.md, plugins.md) |
| running/requirements, running/publish, running/iphone-app, running/commands, running/upgrade, running/backup, running/run-at-login, running/security, running/troubleshooting | new |
| building/protocol, building/app-protocol, building/terminal-protocol, building/plugin-reference, building/dictation-frontend | synced (protocol.md, app-protocol.md, terminal-protocol.md, plugin-authoring.md, dictation-frontend.md) |
| building/architecture, building/write-a-plugin, building/plugin-ui, building/write-a-client, building/agent-skills, building/contribute, building/design-rules | new |
| reference/faq, reference/changelog, reference/licence | new |

The sync rewrites relative links between product pages to these slugs, rewrites image
paths, and replaces the owner's hostnames with `workstation.example.ts.net`.

## Media

Real captures of the product on invented demo worlds (`plan/media.md`,
`plan/use-cases.md`). Nothing drawn to look like the product. No real names, hostnames,
home paths, emails, or tokens in any frame.

- Files: `site/public/media/<slug>.<ext>`. Clips and films: `.mp4` (H.264, yuv420p,
  faststart, no audio unless a film) plus `<slug>.jpg` poster. Stills: `.png` or `.webp`;
  when there are two themes, `<slug>-dark` and `<slug>-light`.
- One manifest file per asset, `media/manifest/<slug>.json`:

```json
{ "slug": "question-buttons", "kind": "clip", "surface": "iphone",
  "src": "/media/question-buttons.mp4", "poster": "/media/question-buttons.jpg",
  "width": 1170, "height": 2532, "seconds": 9,
  "alt": "A question card with two options on a phone; one is tapped",
  "frame": "phone" }
```

  `kind`: clip, film, still. `frame`: phone, browser, terminal, none (what chrome the site
  draws around it; captures contain no device frame themselves). An iPhone still
  (`surface` iphone) is cut to the screen's rounded corners, 62 of its 402 points, and the
  frame follows them. Stills use `src` and optional `srcLight`.
- `phone`, optional: the slug of the take made at phone size, which the site shows under
  760 px in place of this one, with a "Desktop view" control that opens this one enlarged.
  A list of slugs stacks them, each labelled by its surface. A capture that already reads
  at phone width names itself, and gets no control. It is set by hand; the capture scripts
  keep it. A phone take is the native iPhone capture, the web client at 390 wide
  (`<slug>-web`), or the terminal at a phone-sized grid (`<slug>-phone`, the chooser in its
  compact layout).
- The site and docs read the manifests at build. A page asks for a slug; if it has no
  manifest the build prints it in a "missing media" list and the page renders without
  that visual, never with a mock-up. `bun run check:media` in `site/` exits non-zero
  while anything is missing.

Slugs (clips unless noted):

`hero` (film, 20 s loop), `tour` (film, 90 s), `film-developers`, `film-founders`,
`film-friends`, `film-families`, `film-video` (films),
`one-conversation`, `plugin-page`, `chooser-jump`, `chooser-compact`, `chooser-preview`,
`overview-answer`, `question-buttons`, `approval`, `voice-note`, `listen`, `voice-mode`,
`working-line`, `usage`, `simple-advanced`, `marks-photo`, `marks-video`, `cue-sheet`,
`marks-audio`, `queue`, `page-pinned`, `change-diff`, `schedule-history`, `webhook-run`,
`new-agent`, `new-manager`, `team-tree`, `restore`, `live-activity`, `alert-timer`,
`share-sheet`, `tab-labels`, `hud`, `hud-section`, `dictation`, `telegram`, `add-person`,
`share-project`, `end-share`, `sandbox-project`, `search`,
stills: `screen-terminal`, `screen-browser`, `screen-iphone`, `screen-lock`,
`screen-telegram`, `screen-desktop`, `still-chooser`, `still-overview`, `still-chat`,
`still-question`, `still-approval`, `still-schedules`, `still-tasks`, `still-settings-people`, `still-agent-terminal`, `still-chooser-full`, `screen-terminal-full`.

Added by the web capture (`media/README.md`):

- The web client at phone width, `"surface": "web-phone"`: `question-buttons-web`,
  `approval-web`, `voice-note-web`, `listen-web`, `working-line-web`, `marks-video-web`,
  `cue-sheet-web`, `page-pinned-web`, `new-agent-web`, `share-project-web`,
  `simple-advanced-web`.
- The full 1440×900 window of a desktop web clip or still whose slug is the focused view:
  `<slug>-full` for `overview-answer`, `usage`, `queue`, `schedule-history`, `search`,
  `change-diff`, `marks-photo`, `marks-audio`, `webhook-run`, `sandbox-project`,
  `team-tree`, `plugin-page`, `screen-browser`, `still-overview`.
- The focused view of a still whose slug is the full window: `<slug>-focus` for
  `still-chat`, `still-question`, `still-approval`, `still-schedules`, `still-tasks`,
  `still-settings-people`.

Added for the films (`media/films`, `media/README.md`):

- Four takes of one question, with `marks` in their manifests: `chooser-question`,
  `agent-question` (terminal), `question-arrives-web`, `question-elsewhere` and
  `question-elsewhere-full` (web).
- Stills of the other worlds: `friends-chat-web`, `family-chat-web`, `family-people-web`,
  `company-pricing-web`, `company-overview`.
- Vertical cuts, 1080×1920: `hero-vertical`, `tour-vertical`. A captioned film's manifest
  has `captions`, the path of its `.onscreen.srt`.

Added by the iPhone capture (`media/capture/ios/README.md`), `"surface": "iphone"`:

- Stills: `still-ios-chat`, `simple-mode` and `advanced-mode` (the two halves of
  `simple-advanced`), `marks-photo-ios`, `family-list`, `company-report`, and one key beat
  of each other world: `beat-family`, `beat-friends`, `beat-company`.
- The hero film's take of the question on iPhone, with `marks`: `question-arrives`.
- Where a plain slug is now an iPhone clip, its still is `<slug>-still`: for `screen-iphone`,
  `question-buttons`, `approval`, `working-line`, `voice-note`, `listen`, `marks-video`,
  `cue-sheet`, `new-agent`, `share-project`. The still's files keep the plain name
  (`<slug>-dark.png`, `<slug>-light.png`).

Added for secrets, forges, and switching a model (`media/capture/web/latest.ts`), each a
focused desktop still with its phone take `<slug>-web`: `secret-request`,
`secrets-settings`, `forges-issues`, `forges-item`, `model-effort`.

Added as phone takes (`media/capture/web/phone.ts`, `media/capture/terminal/run.py`):

- Stills of the web client at 390 wide, `"surface": "web-phone"`: `still-overview-web`,
  `overview-answer-web`, `queue-web`, `schedule-history-web`, `search-web`, `change-diff-web`,
  `marks-audio-web`, `webhook-run-web`, `sandbox-project-web`, `team-tree-web`,
  `plugin-page-web`, `usage-web`, `restore-web`, `still-tasks-web`,
  `still-settings-people-web`, `screen-browser-web`, `still-chat-web`.
- The terminal at a phone-sized grid: `still-agent-terminal-phone` (50×30), `tab-labels-phone`
  (54×20, two agents), `chooser-preview-phone` (48×24: the compact layout has no preview, so
  Shift+Enter shows the agent's terminal on the whole screen).

A capture agent may add slugs; it adds them to this list.

## Rules that hold everywhere

- Copy comes from `plan/copy.md` and `plan/positioning.md`. No numbered steps on any
  page: a sequence is a line with dots and verb-led labels. No "it's not X, it's Y",
  no "no X, no Y, no Z" lists, no rule-of-three padding, no em dashes in headlines, no
  exclamation marks, no emoji, no words like seamless, powerful, unlock, supercharge.
- Never name or link another product as a reference or comparison.
- Design comes from `plan/design.md`: monochrome, the product's tokens, hairlines, radii
  4/6/8, IBM Plex Sans and JetBrains Mono, weights 400 and 500, sentence case, state
  glyphs as the only colour outside footage. Light and dark follow the system.
- The product repo (`~/projects/vendetta`) is read-only from here. If the product must
  change (a mock world, a UI test), work in a git worktree of it under
  `~/projects/vendetta-wt/<name>` on a branch of your own, commit there, and report the
  branch. Never touch its `main` or another agent's worktree.
- Other agents are building product features on this host and have priority. Run
  heavy work under `nice -n 15`. Never take `tests/slot` locks. Don't use ports 8797,
  8798, 5180, 5181, 8743, 8790.
