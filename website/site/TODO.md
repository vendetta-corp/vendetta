# Open items

Copy that is held back from the rendered pages until a fact arrives or a check is done.
Markers are from `plan/copy.md`.

## Needs a fact

| Item | Where it goes | Now |
| --- | --- | --- |
| `[NEED: org]` GitHub organisation | `GITHUB_URL` in `src/lib/site.ts`: install commands, nav, footer, licence link | `github.com/vendetta-sh/vendetta`, per CONTRACT.md |
| `[NEED: address]` contact address | `CONTACT_EMAIL` in `src/lib/site.ts`: commercial licence on /pricing and /licence, vulnerability reports on /security, removing an address on /privacy, the waitlist error line | Empty. /pricing and /licence point to a GitHub issue; "Reporting a vulnerability" on /security and "Removing your address" on /privacy are left out until it is set, and both pages need them before launch. The waitlist error reads "That didn't save. Try again." |
| TestFlight link | `TESTFLIGHT_URL` in `src/lib/site.ts`: hero note, FAQ, /install, /invited, use case pages | Empty. Pages say "on TestFlight" with no link |
| `[NEED: name or handle]` footer line "Vendetta is built by … and runs the agents that build it." | Footer | Left out. Also `[VERIFY: owner is happy to say this]` |
| `[NEED: the exact steps, from the played run]` how a friend reaches the host | /friends, "What it needs" | Says what the product docs say: invite them to your tailnet, or share the machine |
| FAQ: "Do the people I add need their own Claude or Codex account?" | Landing FAQ | Left out until the provider's terms are read. /friends says the shared project's agents run on the sharer's Claude account |
| `[NEED: version]` first release | /changelog | Empty state, linking the commit history |

## Needs a check

| Item | Where | Now |
| --- | --- | --- |
| `[VERIFY]` "Stop Vendetta and they keep running." | Landing, "Your agents stay where they are" | Left out |
| `[VERIFY: live on a second device]` the checklist ticks on both phones | /families subhead and the "Tick it at the shop" beat | Settled by plan/gaps.md: a page's ticks are per person. The subhead stops at "The agent keeps the list." The beat says your ticks stay on your own phone and the agent updates the list |
| `[VERIFY: true once the films are made]` "The films on this site were reviewed this way." | /video | Left out |
| Approvals are required by default for agents Vendetta starts on the host; agents in containers don't ask | /security, "Approvals" | Written as decided in the repo README. The product README still says managed agents launch with tools auto-approved. Check the product default has changed before launch |
| "View terminal" is a snapshot, not live | Nowhere | No page says "live terminal on your phone" |
| A shared project's agents run in a container, and containers run Claude Code only | /friends, /families note | From plan/features.md's findings. The same finding says machines have no Master, while the product's People doc gives each person a Master in a container; the landing copy ("their own Master") is kept as written in copy.md |

## Media

Not captured, so its place shows text only. `bun run check:media` lists the pages.

| Slug | Asked for by | Why it is missing |
| --- | --- | --- |
| `share-sheet` | Landing grid of what the apps do (it shows the other eight), /features, /tour | Needs the native iPhone app in the simulator |
| `live-activity` | /features, /tour | Needs the native iPhone lock screen in the simulator |
| `telegram` | /features, /tour, /use-cases | Needs a real Telegram account and bot; never drawn |
| `dictation` | /features, /tour, /use-cases | The dictation card shows on the desktop HUD; there is no capture method for the HUD here (`hud` is the product README's own picture) |
| `hud-section` | /features, /tour | The same: a custom HUD section needs a HUD running on a lit desktop with a demo section |

Other open items:

- `secret-request`, `secrets-settings`, `forges-issues`, `forges-item`, and `model-effort` come
  from the product's web mock; there is no native iPhone or chooser capture of them.
- The five use case films (`film-developers`, `film-founders`, `film-friends`,
  `film-families`, `film-video`) have no portrait cut, so a phone shows the wide film with
  "Desktop view". `tall(...)` in `media/films/src/films.ts` makes one.
- The terminal's phone takes wrap the fixture agent's long lines at the pane's edge, in
  the middle of a word, where a real agent would wrap at a space.
- The WebKit check runs Playwright's Linux WebKit with an iPhone profile, not Safari on a phone.
- Link preview images in `public/og/` are the logo and the page headline. plan/design.md
  also wants the page's main visual cropped on the right, from the Remotion template.

## Not built

- Star count in the nav is off until the repository is public (`GITHUB_STARS=1`).
- Analytics: none, as plan/site.md allows.
- WebM copies of films: the manifest names one `src`; the site serves the MP4.

## From plan/gaps.md

What the pages now say, and what to change back if the product changes first.

| Gap | Pages say |
| --- | --- |
| No tmux key is bound on a new install | The chooser opens with `vendetta tui` or a key you bind under `[plugins.host-tmux.keys]` (/install, /developers, /features, landing) |
| Alerts, timers, and Live Activities from a container agent never arrive | "An agent on your computer" sends them; /features says container agents can't |
| A schedule in a container project always starts a new agent | /families "Get asked on Friday" and /features "Schedules" |
| A shared project's agents run on the sharer's Claude login | /friends, "A Claude account" |
| A friend outside the tailnet needs Tailscale | /friends, /families, /invited |
| Container video and audio stay links | Note on /video |
| Leads without a declared member are plain members | The file on /founders declares one member under each lead |
| Usage strip is web-only | /features "Usage": web client on a wide screen, and the iPhone lock screen |
| iPhone push on a TestFlight build needs the publisher's APNs key | Not settled. /features "Notifications" and the /security table still list iPhone push |
