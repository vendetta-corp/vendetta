# Work

Order, dependencies, and who does what. Each stage ends with something the owner looks
at and approves before the next spends effort on it.

## Stages

```
Decide ─► Play the use cases ─► Demo worlds ─┬─► Films and stills ─┐
                 │                           │                     ├─► Site ─► Quiet launch ─► Announce
                 └─► Product gaps fixed ─────┴─► Docs ─────────────┘
Release work (approval default, TestFlight, repository) runs alongside from the start
```

| Stage | Produces | Owner approves |
| --- | --- | --- |
| Decide | Answers to the decisions in the plan's README | The headline, the name check, the blockers |
| Play the use cases | Four runs on throwaway people, gap list, typed commands | Which gaps are fixed before launch, which use cases stay |
| Spikes | Frame-stepped web capture, Remotion render on this machine, iPhone capture on the Mac runner, live page state on a second device | Go or fallback for each |
| Demo worlds | Four scripted worlds in the mock, cast sheets | The content on screen |
| Design ([design.md](design.md)) | Token page, three hero options built in code, one use case page, the docs shell | The direction, before other pages are built |
| Copy | Landing and four use case pages, reviewed | The voice, before the rest is written |
| Films | Hero loop first, then developer film, clips, the other three, the launch film | Each render, through marks in the app |
| Docs | Start pages and guides first, then the splits and the new reference pages | The Start path, by watching a tester |
| Release work | Approvals on by default, TestFlight, CI, repository files | First-run test results |
| Site | All pages, on a preview URL | Every page on a phone and a desktop |
| Quiet launch | Public repository and site, invited testers | Fixes done |
| Announce | Posts | Their final wording |

## Agents

Contract first, then one agent per surface, each on its own branch with a change the
owner can read:

| Agent | Scope |
| --- | --- |
| Use case runner | Plays the four runs on throwaway people, files gaps, drafts the guides' commands |
| Worlds | The mock's worlds, world selector, steppable clock |
| Capture: web and terminal | Frame capture on this machine |
| Capture: iPhone | UI tests and recording on the Mac runner |
| Films | The Remotion project, shots, compositions, renders |
| Site | Astro build, layouts, pages |
| Copy | Drafts from the played runs |
| Copy review | Fresh reviewer per page, never the writer |
| Design review | Unslop audit of each built section, never the builder |
| Docs | Restructure, new pages, generated reference |
| Release | Approval default, TestFlight, CI, repository hygiene |

Reviewers are separate agents that haven't seen the brief, so they judge the page and
not the intent.

## Risks

| Risk | What happens | Guard |
| --- | --- | --- |
| The friends or family run needs a workaround | A film promises what a stranger can't do | Play before filming; cut or fix |
| Mac runner offline | No iPhone footage | Check it first; fallback is one real-phone recording session with the owner |
| Frame-stepped capture doesn't hold with the client's WebSocket | Web footage stutters | Spike first; fallback to screencast recording |
| Films drift from the product | Old interface on the site | Films are re-rendered by the release workflow |
| Copy slides into template phrasing over many pages | Reads generated | The banned list as a CI grep on the site's content, plus the fresh reviewer |
| Scope | Everything waits for everything | Launch set below |

## Launch set

Must ship: landing, /developers, /install, /security, /pricing, docs Start pages and
the developer guide, hero loop, developer film, twelve clips, the TestFlight link, approvals
on by default, repository files.

Should ship: the other three use case pages and films, /features with all clips, the
launch film, the full docs restructure.

After: the interactive demo, App Store listing, page-only use cases as posts, hosted
service pages.
