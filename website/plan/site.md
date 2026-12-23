# Site

## Stack

| Choice | Why |
| --- | --- |
| Astro, static output | Marketing pages and docs in one build, almost no client JavaScript. |
| Own layouts for docs, with Pagefind for search | One design across marketing and docs. A stock docs theme would look like every other project's docs. |
| Cloudflare Pages at vendetta.sh, built by Forgejo CI from this repo | Static, free, the owner already uses Cloudflare. |
| Videos as MP4 (H.264) and WebM with poster images, on R2 | Self-hosted, no third-party player or tracker. |
| Cookieless analytics, or none | The product's promise is that nothing leaves your computer unasked. The site should behave the same. |
| Waitlist form posting to a Worker that stores the address | One field. No account, no newsletter tool on the page. |

Docs source stays in the product repo (`docs/`) so it changes with the code. The site
build checks out the product repo at a tag and renders it. See [docs.md](docs.md).

## Pages

```
/                     landing
/developers           use case
/founders             use case
/friends              use case
/families             use case
/video                use case: edit a video with an agent
/use-cases            index, with the five page-only cases
/features             every capability from plan/features.md, grouped, each with a clip
/tour                 the launch film and the capability clips in one place
/install              install, pair, first agent (the docs quickstart, designed)
/pricing              free and self-hosted now, hosted later, commercial licence
/security             what runs where, what leaves the computer, approvals
/docs/…               documentation
/changelog            releases
/invited              "You've been invited": for a person added by a host
/press                logo, screenshots, films, one-paragraph description
/privacy  /licence
```

Nav: logo, Use cases, Features, Docs, GitHub (with star count fetched at build), one
button "Install". Footer: the same links plus Changelog, Security, Press, licence.

## Design direction

[design.md](design.md) says what the sites look like and why: the apps' colours with the
apps' meaning, round cards lit in them, Inter, light and dark. These rules hold on top of it.

- No numbered steps anywhere. A sequence is a path with a line and rings, a before and
  after, or the film.
- Every screenshot and film shows the real product on the demo world. No drawn mockups
  of features, no stock photos, no generated people.
- Line icons from one set, only where they name something. No emoji.
- One main and one second action per page.
- Every page opens and reads without its films: with reduced motion a poster stands there.

## Landing page structure

| Section | Job | Visual |
| --- | --- | --- |
| Hero | Say what it is and for whom | Hero film (terminal at a desk, then the phone) |
| Audience switch | Let each visitor see themselves | Four tabs; each swaps the film and one line, and links to its page |
| The waiting agent | Name the problem with a scene | Overview board, one agent in the "needs you" lane |
| Questions as buttons | The core capability | Clip: question card, tap, agent continues |
| One conversation | Move between terminal, phone, and browser | Three frames in a row showing the same turn: terminal, phone, browser |
| Talk and listen | Voice notes, Listen, voice mode | Phone: a voice note with its transcript, then the Listen bar on the reply |
| Point at the frame | Marks on video, photos, audio | The video viewer with a boxed frame, the filmstrip, and the narration cue list |
| See what it's doing | The working line, the plan, the lock screen | The working line open to the plan, beside a lock screen |
| Your agents stay where they are | "Doesn't get in the way", proven | The agent's own terminal, untouched |
| Every screen | Breadth of surfaces | One row: chooser, web, iPhone, Telegram, HUD, lock screen, each a still that plays on hover |
| What else it does | Capabilities | Uneven grid of eight clips, linking to /features |
| Agents that lead agents | Master and managers | The team tree from the overview |
| Plugins | It can be extended, and most of it already is | A short plugin file beside the page it adds in the app |
| Sharing and people | Share a project, each from your own phone | Two phones, one shared chat, each message signed |
| Yours | Self-hosted, what leaves the computer | The architecture diagram, redrawn in the site's type |
| Works with | Provider table | Table from the README |
| Hosted later | Waitlist | One field |
| Install | The commands | Code block with a copy button |
| FAQ | Objections | Six questions |

## Use case page structure

Headline in the audience's words, the use case film, the beats as a vertical path with
a clip or still at each dot, the config or command that makes it work, what it needs
(a computer that stays on, a provider login, who installs what), a link to the guide,
install button.

## Interactive demo (after launch)

The web client already runs against a scripted mock. Running that mock in the browser
would let a visitor click through the real client on the demo world from the landing
page. It is the strongest possible hero and it is real work: plan it as the first
post-launch project, and launch with films.

## Acceptance

- Lighthouse performance and accessibility 95+ on mobile for every marketing page.
- No layout shift from films: every video has fixed dimensions and a poster.
- Works with JavaScript off, apart from the audience switch and search.
- Films under 2.5 MB each for clips, hero under 4 MB, lazy-loaded below the fold.
- Every page passes the unslop checklist and the copy checks in
  [positioning.md](positioning.md).
