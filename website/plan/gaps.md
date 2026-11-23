# Product gaps the build found

Found while writing the docs from the code (2026-11-17). Each either gets fixed in the
product before launch or the copy, guide, and film say what really happens.

## Change what the site may claim

| Gap | Where it bites |
| --- | --- |
| Managed agents still start with tools auto-approved on `main`; approvals-by-default is decided but not built | Landing, /security, Start pages, FAQ all state the decided behaviour |
| A page's state is per person. A tick by one person does not show on another's copy, and an open page doesn't refresh | The family film's centre shot and the "shared list" copy |
| Alerts, timers, and Live Activities from an agent in a container are accepted and never reach the host | Family oven timer; any invited person's agent |
| Agents in containers get only the `vendetta` skill, not `vendetta-pages` or `vendetta-alerts` | Family and friends guides need an extra host command |
| Video, audio, and subtitle tracks from a container project stay links; images attach | /video for anyone working in a container |
| A schedule in a container project always starts a new agent; the web editor offers "Same agent each time" and it fails at run time | "Friday 17:00 asks both" |
| Agents in a shared project run on the sharer's Claude login | Friends page; the provider-terms question in release.md |
| A friend outside the tailnet needs their own Tailscale account and app | Friends guide; slowest part of the run |
| Push on a TestFlight build needs the publisher's APNs key on the self-hoster's server | Open decision: relay |
| A new install binds no tmux keys; the README says Alt+s is bound for you | First-agent tutorial, hero copy "one key" |
| The plan's `vendetta.toml` example leaves leads as plain members | Founder page and film: add a declared member under each lead |

## Product docs and help that are wrong

- `docs/plugins.md` "Write one": the throwaway-worker recipe writes `[master] socket`, which the config refuses.
- `docs/plugins.md` lists 16 shipped plugins; the code has 17 (`tui`).
- `docs/app-protocol.md`: says a page's state is the same on every device; says IDs are strings while `snapshot.seq` is a number.
- `docs/apps.md`: says the working bar shows no tool call; it does.
- `docs/dev/people.md`: mentions viewer and collaborator roles that don't exist.
- `vendetta share --help`: says "projects and chats"; only whole container projects can be shared.
- The `vendetta` skill says the owner can watch the terminal live; the apps show a snapshot with Refresh.
- The apps have no Pause/Resume for schedules, only an Enabled switch.
- Manual server entry on iPhone rejects an `https://` address.
- Version: code says 0.1.0, no tags; the plan says 0.9.
- No contact address for the commercial licence anywhere in the repo.

## Found by the Using it and Running it pages

| Finding | Effect |
| --- | --- |
| "View terminal" in the apps is a snapshot of the last 200 lines with Refresh | No "live terminal on your phone" claim; the skill's wording is wrong |
| The usage strip is web-only (wide screens, the Master's provider). iPhone has usage on the lock screen activity and per chat | Usage clip is shot on web |
| The Progress redesign (strip, card, short updates) is on unmerged branches; `main` has the working line with the live tool call | `using/progress` and the "See the step it's on" clip are redone when it merges |
| Voice notes default to 15 minutes, not five | Fixed in features.md |
| Voice mode stays on "The agent needs you on screen" after a question until restarted | Voice mode page says so; worth fixing |
| Search across chats opens the chat at its end, not at the hit | No "jump to the message" claim |
| The web client has no manifest, so iPhone web push after "Add to Home Screen" is unconfirmed | Left out of the docs |
| `docs/apps.md`: says audio marks are web-only (iPhone has them); omits two web shortcuts | Product docs fix |
| Simple mode differs between web and iPhone (Make Ephemeral, "Running" vs "Working") | Product fix or doc note |
