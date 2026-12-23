# Site

## Stack

| Choice | Why |
| --- | --- |
| Astro, static output | Almost no client JavaScript. |
| Astro Starlight for the docs, restyled, with its Pagefind search | One design across both sites, and navigation, search, and anchors that are kept up by others. |
| Cloudflare Pages, built and deployed by GitHub CI from this repository | Static and free. |
| Videos as MP4 (H.264) with poster images, on R2 | Self-hosted, no third-party player or tracker. |
| No analytics and no cookies | Nothing leaves your computer unasked, and the site behaves the same. |

The docs' source stays in the repository's `docs/`, so it changes with the code; `bun run sync`
copies it into the site. See [docs.md](docs.md).

## Pages

```
/                     landing
/developers           use case
/founders             use case
/friends              use case
/families             use case
/video                use case: edit a video with an agent
/use-cases            index, with the smaller jobs
/plugins              every plugin by kind, and a page for each
/workflows            the workflows that ship, and a page for each
/install              install, pair, first agent (the docs quickstart, designed)
/security             what runs where, what leaves the computer, approvals
/changelog            what changed, by day
/invited              "You've been invited": for a person added by a host
/press                logo, screenshots, films, one-paragraph description
/privacy  /licence
docs.vendetta.sh      documentation
```

Nav: logo, Use cases, Features, Plugins, Workflows, Docs, light or dark, one button
"Install". Footer: the same links plus Changelog, Security, Press, Privacy, licence.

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
| Hero | Say what it is, and show how it fits together | The map: every app around the computer the agents run on |
| What it does, and on which app | The capabilities people reach for first, then all of them by app | A group's list beside the stage with its captures |
| Works with | The agents it follows | A card per agent, with what it reports |
| Your agents stay where you started them | "Doesn't get in the way", proven | The agent's own terminal, then the chooser over it |
| Sharing | Share a project, each from your own phone | What can be shared, beside the commands that share it |
| What leaves your computer | Self-hosted, every connection named | A list, each entry off until you turn it on |
| Close | The commands | Code block with a Copy button |

## Use case page structure

Headline in the audience's words, the use case film, the beats as a vertical path with
a clip or still at each ring, the config or command that makes it work, what it needs
(a computer that stays on, a provider login, who installs what) with a link to the guide,
install button.

## Interactive demo (after launch)

The web client already runs against a scripted mock. Running that mock in the browser
would let a visitor click through the real client on the demo world from the landing
page. It is the strongest possible hero and it is real work: plan it as the first
post-launch project, and launch with films.

## Acceptance

- Lighthouse performance and accessibility 95+ on mobile for every marketing page.
- No layout shift from films: every video has fixed dimensions and a poster.
- Reads with JavaScript off. The map, the stage, the full list by app, search, the theme
  button, and the switches inside a page need it.
- Films under 2.5 MB each for clips, hero under 4 MB, lazy-loaded below the fold.
- Every page passes the unslop checklist and the copy checks in
  [positioning.md](positioning.md).
