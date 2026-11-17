# Use cases, played for real

Each use case is run end to end on a throwaway setup before anything is written or
filmed about it. One run produces four things: the demo world (fixtures), the footage,
the guide in the docs, and a list of product gaps it exposed. A use case that can't be
played without a workaround is fixed in the product or cut from the launch.

## How a use case is played

- A throwaway person on the owner's computer per cast member (`vendetta instance add`),
  never the owner's real projects and never an existing person's instance.
- Real providers for the run that finds gaps. The mock (`web/mock`, `MOCK_DEMO=1`) for
  the run that is filmed, so footage is repeatable and holds no private data.
- A cast sheet with invented names, a project name, and realistic content. All four
  worlds live side by side in the mock as selectable worlds.
- A written beat list: what the person does, what they see, on which surface.
- After the run: gaps filed in the product repo, the guide drafted from what was
  actually typed, the beat list turned into a storyboard ([media.md](media.md)).

## Developer: eight agents, four projects

**Cast:** Mara, backend developer. Projects `atlas-api`, `atlas-web`, `infra`, `hub`
(the existing demo world).

| Beat | Surface | Shows |
| --- | --- | --- |
| Mara starts work on a migration and a flaky test in two projects | Terminal, chooser | Alt+s, projects with counts, jump hints |
| She opens the overview; one agent is already asking | Terminal, Alt+w | Lanes by what agents need |
| She leaves. On the train a question arrives as buttons | iPhone lock screen, chat | Live Activity count, question card |
| Claude asks to run a migration; she reads the command and taps Allow once | iPhone | Approval card |
| She dictates a follow-up as a voice note | iPhone | Voice note becomes a prompt |
| The agent finishes with a change; she reads the diff and marks one line | iPhone | Changes, page marks |
| It sends a screen recording of the fixed UI; she marks the frame that is still wrong | iPhone | Marks on video |
| She starts a manager over three agents to finish the release | iPhone | New Manager, team folded under it |
| Back at her desk, yesterday's conversation is restored with Enter | Chooser | History and restore |
| A nightly schedule runs the dependency check; one failed run is stopped | Web | Schedules, run history |

**Guide:** "Run several agents and answer them from your phone".
**Gaps to watch:** first-run friction (Rust toolchain, tailnet), what a visitor without
tmux sees, pairing on a phone without the iPhone app.

## Founder: a company in a file

**Cast:** Ilya, founder of a two-person company selling a booking tool. Project
`northwind`.

`vendetta.toml` declares the structure, and the film shows the file next to the app:

```toml
[agents.chief]
name = "Chief of staff"
manager = true

[agents.eng]
name = "Engineering lead"
manager = "chief"

[agents.growth]
name = "Growth lead"
manager = "chief"

[agents.support]
name = "Support lead"
manager = "chief"

[schedules.monday]
cron = "0 8 * * 1"
agent = "chief"
prompt = "Collect last week's work from each lead and report."
```

| Beat | Surface | Shows |
| --- | --- | --- |
| Ilya writes the file and trusts it in the app | Editor, iPhone | Project file, trust prompt |
| The team appears: chief, three leads, their members under each | Web overview | Frames with lines from each agent to the ones it started |
| A webhook from the support inbox starts a triage run | Web | Webhooks, schedule run history |
| Monday 08:00: one report from the chief, with links into each lead's reply | iPhone | Manager relay, conversation links |
| The growth lead answers with a page comparing three pricing options; Ilya picks one on the page | iPhone | Pages that send back |
| Ilya talks to the Master while walking: "what is engineering blocked on?" | iPhone voice mode | Master by voice, read aloud |
| An approval that only he can give waits on the lock screen | iPhone | Approvals stay with the owner |

**Guide:** "Run a company's recurring work with leads and teams".
**Gaps to watch:** sub-managers need `manager = true` or a declared member to lead a
team (the skill warns about this; the guide must show it right), usage limits with many
agents, what a non-coding lead needs in its brief.

## Friends: one project, three phones

**Cast:** Dessi hosts. Tom and Rui join. Project `trail-maps`, a hiking route app.

| Beat | Surface | Shows |
| --- | --- | --- |
| Dessi adds Tom and Rui in Settings → People and sends each a pairing code | iPhone | People, pairing |
| She makes `trail-maps` a container project and shares it with both | iPhone | Container project, share |
| Tom pairs in his browser and prompts the agent from his own account | Web, phone layout | A person's own Vendetta |
| Each message shows who sent it; the agent answers Tom by name | Chat | Shared conversation, sender line |
| Rui shares a photo of a trail sign from his camera roll; the agent adds the waypoint | iPhone share sheet | Share extension, photos |
| Dessi sees all of it in her own app, and only she can stop or delete | iPhone | Sharer keeps stop and delete |

**Guide:** "Share a project with a friend".
**Gaps to watch, all must be answered before filming:**

- How does a friend outside the host's tailnet reach the host? The docs say "invite them
  or share the machine". Write the exact steps and time them. If it takes more than a
  few minutes, this is the weakest link of the use case.
- Each friend's provider login. The guide leads with their own account. See the note on
  the proxy in [positioning.md](positioning.md).
- A friend without an iPhone build uses the web client on their phone. Film it that way.

## Family: the grocery list

**Cast:** Ani and Peter. Project `groceries`.

| Beat | Surface | Shows |
| --- | --- | --- |
| Peter adds Ani as a person; she pairs her phone and sees Simple mode | iPhone | People, Simple mode |
| He creates `groceries` as a container project and shares it | iPhone | New container project, share |
| Ani sends a voice note: "we're out of olive oil and I need lemons for Saturday" | iPhone | Voice note |
| The agent updates the list and answers with a checklist page, pinned in the chat | iPhone | Pages, pinned page, page state |
| At the shop Peter ticks items; Ani's phone shows them ticked | Two iPhones | A page's shared state |
| Ani shares a photo of a recipe; the agent adds what's missing | iPhone share sheet | Photos as prompts |
| Friday 17:00 the agent asks both: "anything for the weekend?" | Lock screens | Schedule to a shared conversation |
| Peter starts a 20-minute oven timer by asking; it sounds with notifications muted | iPhone | Alerts and timers |

**Guide:** "Add a family member and share a list". Written for the host. A second,
one-page guide "You've been invited to Vendetta" is for the person invited, with no
terminal in it.
**Gaps to watch:** does a pinned page update live on a second device (verify, it decides
the centre shot of the film), everything a Simple mode user can reach by accident, what
Ani sees when the host's computer is asleep.

## Video: edit with an agent, review from the phone

**Cast:** Lena, who makes product videos. Project `launch-film`.

| Beat | Surface | Shows |
| --- | --- | --- |
| Lena asks for a 40-second cut from her screen recordings | iPhone, voice note | Voice note, transcript |
| The agent works; the working line shows "4 of 6, rendering" | iPhone | Progress |
| The cut arrives and plays in the chat | iPhone | Inline video, viewer |
| She scrubs to a frame, boxes a typo on screen, says "wrong logo here" | iPhone | Mark on a frame, spoken note |
| She marks In and Out on a slow stretch: "cut this in half" | iPhone | Segment mark |
| She opens the narration and rewrites one line | iPhone | Cue sheet, suggested change |
| A sound effect is too loud; she marks the moment on its waveform | iPhone | Audio mark |
| The next cut arrives with all four fixed | iPhone | The loop |

**Guide:** "Review an agent's video from your phone".
This is how this site's own films are reviewed, so the footage is the real review.
**Gaps to watch:** how long a render the chat accepts comfortably on mobile data, and
what the agent needs installed to render.

## More use cases, pages only

No film at launch. One short page each, reusing capability clips:

- Answer agents from Telegram or Discord.
- A training coach with rest timers and a lock screen activity.
- A release checklist as a pinned page.
- A nightly job with a run history instead of cron.
- Dictate to the agent in the window you're in.
