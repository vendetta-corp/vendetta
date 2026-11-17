# Films and stills

## Principle

Every frame shows the real product on a demo world. Nothing is drawn to look like the
product. The pipeline is code, so a UI change re-renders every film and screenshot with
one command, and the README, the docs, and the site never show an old interface.

```
demo worlds  →  capture (per surface)  →  Remotion compositions  →  renders
 fixtures        frame sequences + data     camera, captions, cuts     mp4, webm, png
```

## Demo worlds

One world per use case ([use-cases.md](use-cases.md)), each a scripted timeline: which
agent does what at which second. The web mock already has a demo world; it grows a
world selector and a clock that capture can step.

| World | Cast | Projects |
| --- | --- | --- |
| dev | Mara | atlas-api, atlas-web, infra, hub |
| company | Ilya | northwind, with chief, leads, members |
| friends | Dessi, Tom, Rui | trail-maps |
| family | Ani, Peter | groceries |

Rules: invented names only, plausible content (real-looking commands, diffs, prices),
no real hostnames, emails, or tokens. A check greps every rendered world for the
owner's hostnames and names before a render is published.

## Capture

| Surface | How | Notes |
| --- | --- | --- |
| Web client | Headless Chrome on the mock, time stepped frame by frame, one PNG per frame at 2x | Exact 60 fps with no dropped frames. Spike first: virtual time against the client's WebSocket and animations. Fallback: record through the DevTools screencast. |
| iPhone | The app's UI tests on the Mac runner's Simulator against the same mock, recorded with the Simulator's recorder | Real fonts and symbols. The Linux simulator shows stand-in icons, so it is for rehearsals only. Needs the Mac runner online. |
| Lock screen, Live Activity | Simulator on the Mac runner | Verify the Simulator shows Live Activities for our build; otherwise one take on a real phone with screen recording. |
| Terminal (chooser, overview, tabs) | Owned tmux server with fixture agents; each frame captured as ANSI and drawn on a cell grid in Remotion | Text stays sharp at any zoom, and the existing README capture tools already produce the ANSI. They need the config fixes noted in the owner's tooling folder. |
| HUD | Screen capture on a lit monitor | Stills first. A film of it is optional. |
| Telegram, Discord | Screenshots of a real bot on a test account, in the client's own window | Stills only. Their interface isn't ours to animate. |

Device frames (phone, browser window, terminal window) are drawn in code in the site's
neutral tones, with no brand marks.

## Remotion project

Lives in this repo under `media/`. It borrows working ideas from the Remotion
shot-recipe skill the owner linked: a page camera that moves over a captured screen
with element coordinates from a layout file, a shared shot vocabulary, cuts placed on
beats, seeded randomness so renders are identical. It doesn't adopt that tool whole,
because it captures web pages only and this project has three surfaces.

```
media/
  worlds/          timelines per world
  capture/         web, ios, terminal capture scripts
  src/
    shots/         PageCam, PhoneCam, Terminal, SplitDeskPhone, Caption, Path
    films/         one composition per film below
    stills/        one composition per still
  out/             renders (not committed; published to R2)
```

- 1920×1080 at 60 fps masters; 1080×1920 and 1080×1080 cuts from the same compositions
  with a different camera, not a crop.
- Captions use the site's fonts and are burned in. An `.onscreen.srt` goes with every
  render, and a `.narration.srt` where there is a voice.
- Sound: clips and the hero loop are silent. The launch film and use case films get
  music and a few interface sounds from CC0 sources, with a licence manifest in the
  repo, and each is also rendered without music.
- Voice-over: only on the launch film, and only after the silent cut works. First
  choice is the owner's own voice. Otherwise the narration provider already configured
  for read-aloud, with the script reviewed line by line.
- Remotion is free for individuals and companies of up to three people. A hosted
  service run by a larger company needs its company licence; note it in the service
  plan.
- Linux rendering needs `--concurrency=1` and a local headless shell on this machine;
  confirm in the first spike.

## Review loop

Each render goes to the owner in the Vendetta app with its text tracks. The owner marks
frames and suggests caption changes there, the marks come back as notes, and the film is
re-rendered. This is the product's own marks feature, and the review itself is footage
for the "Point at the problem" clip.

## Films

### Hero loop: 20 s, silent, loops

| Time | Shot |
| --- | --- |
| 0–4 | Terminal: five agents in the chooser, one turns to a diamond |
| 4–7 | Cut to a phone on a table; the lock screen count goes to 1 |
| 7–12 | The question card opens: "Drop `sessions_old`? It has 0 rows." Two buttons |
| 12–14 | A thumb taps "Drop it" |
| 14–18 | Back at the terminal: the agent's line continues, the diamond becomes a dot |
| 18–20 | The board at rest; loop |

One variant per audience tab, same length, cut from that use case's film.

### Launch film: 90 s

Built from the developer world, with one beat each from the other three.

| Time | Beat | Caption |
| --- | --- | --- |
| 0–8 | A desk, six panes, one agent waiting unseen | An agent has been waiting for forty minutes |
| 8–18 | Alt+s, the chooser, jump | One key shows every agent |
| 18–30 | Phone: question card, then an approval | Answer from anywhere |
| 30–40 | Voice note with its transcript, Listen, then a boxed frame on a video | Say it, hear it, point at it |
| 40–52 | Overview with a manager's team; Monday report | Agents that lead agents |
| 52–64 | A page with a checklist, ticked on two phones | Share a project with someone |
| 64–76 | Lock screen, Telegram, HUD in quick cuts | On every screen you own |
| 76–84 | The same turn on terminal, phone, and browser | One conversation on every screen |
| 84–90 | Wordmark, headline, the install command | Free and open source |

### Use case films: 45–60 s each

Five films (the four audiences and the video review) following the beat tables in [use-cases.md](use-cases.md), one caption per
beat, the same grammar: where the person is, what arrives, what they do, what the agent
does next.

The hero loop already shows desk, phone, desk. Every use case film ends back on the
screen it started on, with the conversation where the phone left it.

### Capability clips: 8–15 s each, silent, loop

Used on the landing page, /features, the README (as GIF or MP4), and at the top of the
matching docs page.

| Clip | Surface |
| --- | --- |
| One conversation: type in the terminal, see it on the phone, answer there, back in the terminal | Terminal, iPhone, web in one frame |
| A plugin adds a page: save a short file, the page appears in the app | Editor, web |
| Chooser: open, jump | Terminal |
| Chooser: compact layout over SSH | Terminal at phone size |
| Overview lanes, answer on a card | Web |
| Question as buttons | iPhone |
| Approval: Allow once | iPhone |
| Voice note to prompt | iPhone |
| Read aloud and voice mode | iPhone |
| Voice note: hold, lock, transcript under the waveform | iPhone |
| Listen: the player bar reading a reply | iPhone |
| Voice mode with the Master | iPhone |
| The working line opening to the plan | iPhone |
| Usage: weekly and 5-hour limits | Web |
| Simple mode beside Advanced, same account | Two iPhones |
| Marks on a photo | Web |
| Marks on a video: a boxed frame, an In and Out segment | iPhone |
| Narration cue sheet: change one line | iPhone |
| Marks on an audio waveform | Web |
| The queue: three messages waiting, reordered | Web |
| The chooser's preview, typed into | Terminal |
| A custom HUD section from a script | Desktop |
| Page in the chat, pinned | iPhone |
| Change: read the diff, mark a line | Web |
| Schedule with run history, a stopped run | Web |
| Webhook starts a run | Web |
| New agent composer, ephemeral chat | iPhone |
| New manager over selected chats | iPhone |
| Master by voice | iPhone |
| Restore an ended conversation | Terminal |
| Live Activity and Dynamic Island | iPhone lock screen |
| Alert and timer | iPhone |
| Share sheet into a chat | iPhone |
| tmux tab labels | Terminal |
| HUD cards | Desktop |
| Dictation | Desktop |
| Telegram topic with buttons | Telegram |
| Add a person, pair | iPhone |
| Share a project: share, the other phone gets it, both prompt, messages signed | Two iPhones |
| End a share | iPhone |
| Container project | Web |
| Simple mode | iPhone |
| Search | Web |

### Stills

| Still | Use |
| --- | --- |
| README set, refreshed from the same worlds | README, docs |
| Per-page docs screenshots, light and dark | Docs |
| Open Graph image per page (1200×630) | Link previews |
| GitHub social preview (1280×640) | Repository |
| App Store set (6.9" and 6.5", five screens with a caption each) | App Store, when there is a listing |
| Press kit: board, chat, question, chooser, logo on light and dark | /press |
| Favicon and app icons from the logo | Site |

## Acceptance for every film

- No frame shows a real name, hostname, path under the owner's home, or token.
- Every interface in it matches the current build on the day of release.
- Readable on a phone with sound off: captions at least 44 px at 1080p.
- A viewer who sees only the first five seconds knows what the product does.
- No stock footage, no generated people, no screen that doesn't exist in the product.
