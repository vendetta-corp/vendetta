# Open items

Copy that is held back from the rendered pages until a fact arrives or a check is done.
Markers are from `plan/copy.md`.

## Needs a fact

| Item | Where it goes | Now |
| --- | --- | --- |
| `[NEED: org]` GitHub organisation | `GITHUB_URL` in `src/lib/site.ts`: install commands, nav, footer, licence link | `github.com/vendetta-sh/vendetta`, per CONTRACT.md |
| `[NEED: address]` contact address | `CONTACT_EMAIL` in `src/lib/site.ts`: commercial licence on /pricing and /licence, vulnerability reports on /security, removing an address on /privacy, the waitlist error line | Empty. Pages read "Contact address coming"; the waitlist error reads "That didn't save. Try again." |
| TestFlight link | `TESTFLIGHT_URL` in `src/lib/site.ts`: hero note, FAQ, /install, /invited, use case pages | Empty. Pages read "TestFlight link coming" |
| `[NEED: name or handle]` footer line "Vendetta is built by … and runs the agents that build it." | Footer | Left out. Also `[VERIFY: owner is happy to say this]` |
| `[NEED: the exact steps, from the played run]` how a friend reaches the host | /friends, "What it needs" | Says what the product docs say: invite them to your tailnet, or share the machine |
| FAQ: "Do the people I add need their own Claude or Codex account?" | Landing FAQ | Left out until the provider's terms are read. /friends says each person signs in with their own account |
| `[NEED: version]` first release | /changelog | Empty state, linking the commit history |
| KV namespace id | `wrangler.toml` | Placeholder; create the namespace before the first deploy |

## Needs a check

| Item | Where | Now |
| --- | --- | --- |
| `[VERIFY]` "Stop Vendetta and they keep running." | Landing, "Your agents stay where they are" | Left out |
| `[VERIFY: live on a second device]` the checklist ticks on both phones | /families subhead and the "Tick it at the shop" beat | The subhead stops at "The agent keeps the list." The beat says the checklist is pinned in the chat and doesn't claim live sync |
| `[VERIFY: true once the films are made]` "The films on this site were reviewed this way." | /video | Left out |
| Approvals are required by default for agents Vendetta starts on the host; agents in containers don't ask | /security, "Approvals" | Written as decided in the repo README. The product README still says managed agents launch with tools auto-approved. Check the product default has changed before launch |
| "View terminal" is a snapshot, not live | Nowhere | No page says "live terminal on your phone" |
| A shared project's agents run in a container, and containers run Claude Code only | /friends, /families note | From plan/features.md's findings. The same finding says machines have no Master, while the product's People doc gives each person a Master in a container; the landing copy ("their own Master") is kept as written in copy.md |

## Media

- `still-agent-terminal` is asked for by the landing section "Your agents stay where they
  are" and is not in CONTRACT.md's slug list. Either capture it (an agent's own terminal,
  untouched) or point the section at another slug.
- The hero's right column lists the four agent states until the `hero` film exists.
- Link preview images in `public/og/` are the logo and the page headline. plan/design.md
  also wants the page's main visual cropped on the right, from the Remotion template.
- /tour says the film isn't published while `tour` and every clip are missing.

## Not built

- Star count in the nav is off until the repository is public (`GITHUB_STARS=1`).
- Analytics: none, as plan/site.md allows.
- WebM copies of films: the manifest names one `src`; the site serves the MP4.
