// Every film: which captures, in which order, for how long, under which caption.
// Clip moments come from the captures' own manifests (`marks`), so a re-capture moves them.
import manifest from "./sources.json";
import type { Film, Item, Shot, TimeMap } from "./shots";

const marks = (slug: string): Record<string, number> => (manifest as Record<string, { marks?: Record<string, number> }>)[slug]?.marks ?? {};
const MB = 1_000_000;

// MARK: The question, on three screens

const CHOOSER = "chooser-question";
const PHONE = "question-arrives";
const PANE = "agent-question";
const BROWSER = "question-elsewhere";

/** A clip's time over a film in which its moments fall where the film wants them: [film second, mark or clip second]. */
const sync = (slug: string, points: [number, number | string][], end: number): TimeMap => {
  const at = points.map(([film, clip]): [number, number] => [film, typeof clip === "string" ? marks(slug)[clip] : clip]);
  const out: TimeMap = [];
  // A second around each moment plays at its own speed; between moments the clips rest.
  for (const [film, clip] of at) out.push([film - 0.4, clip - 0.4], [film + 1.2, clip + 1.2]);
  const last = out[out.length - 1];
  out.push([end, last[1] + (end - last[0])]);
  return out.filter(([film], i) => i === 0 || film > out[i - 1][0]);
};
/** The same map seen from a shot that starts `from` seconds into it. */
const later = (map: TimeMap, from: number): TimeMap => {
  const first: [number, number] = [0, mapAt(map, from)];
  return [first, ...map.filter(([film]) => film > from).map(([film, clip]): [number, number] => [film - from, clip])];
};
function mapAt(map: TimeMap, t: number): number {
  if (t <= map[0][0]) return map[0][1];
  for (let i = 1; i < map.length; i++) if (t <= map[i][0]) return map[i - 1][1] + ((t - map[i - 1][0]) / (map[i][0] - map[i - 1][0])) * (map[i][1] - map[i - 1][1]);
  return map[map.length - 1][1];
}

// Hero: the terminal asks at 2.5 s, the card reaches the phone half a second later, the
// tap lands at 10.3 s, and the chooser shows the agent working again at 13.5 s.
const HERO_END = 20;
const heroPhone: TimeMap = [
  [0, 0],
  [3.0 - 0.4, marks(PHONE).asked - 0.4],
  [3.0 + 0.8, marks(PHONE).asked + 0.8],
  [10.3 - 1.4, marks(PHONE).tapped - 1.4],
  [HERO_END, marks(PHONE).tapped + HERO_END - 10.3],
];
const heroChooser: TimeMap = sync(CHOOSER, [[2.5, "asked"], [13.5, "answered"]], HERO_END);
const heroItems = (from: number): Item[] => [
  { slug: CHOOSER, map: later(heroChooser, from) },
  { slug: PHONE, map: later(heroPhone, from) },
];
const hero: Shot[] = [
  { dur: 5, layout: "desk", items: heroItems(0), push: 0.02, origin: [0.3, 0.62] },
  { dur: 7.5, items: [{ ...heroItems(5)[1], zoom: 1.35, focus: 0.55 }], push: 0.02, origin: [0.5, 0.45] },
  { dur: 7.5, layout: "desk", items: heroItems(12.5), cam: 1.02, push: -0.02 / 1.02, origin: [0.3, 0.62] },
];

// One conversation: the question is on all three; the phone answers at 3.3 s and the others follow.
const oneEnd = 11;
/** A clip that rests on its question, then plays on from just before a moment of its own. */
const rest = (slug: string, film: number, name: string): TimeMap => [
  [0, marks(slug).asked + 1],
  [film - 1.5, Math.max(marks(slug).asked + 1, marks(slug)[name] - 1.5)],
  [oneEnd + 4, marks(slug)[name] - 1.5 + oneEnd + 4 - (film - 1.5)],
];
const one: Shot[] = [
  {
    dur: oneEnd,
    push: 0,
    items: [
      { slug: PANE, map: rest(PANE, 3.8, "answered") },
      { slug: PHONE, map: rest(PHONE, 3.3, "tapped") },
      { slug: BROWSER, map: rest(BROWSER, 3.8, "answered") },
    ],
  },
];

// The same two loops for a tall screen: the terminal above the phone, and the phone alone for the tap.
const heroTall: Shot[] = [
  { dur: 5, items: heroItems(0), push: 0.015 },
  { dur: 7.5, items: [heroItems(5)[1]], push: 0.02 },
  { dur: 7.5, items: heroItems(12.5), cam: 1.015, push: -0.015 / 1.015 },
];

// MARK: Films with captions

// Phone shots use the iPhone app's takes (plain slugs). A `-web` take stays where the native one
// is another conversation than the film's story, stops short of the beat, or does not exist.
type Part = [number, number, number, number];
/** A wide capture alone: it spans the frame; `focus` is the part of its height that shows (0 top, 1 bottom). */
const clip = (slug: string, from: number, dur: number, caption: string, focus = 0, rate = 1, more: Partial<Item> = {}): Shot => ({ dur, caption, items: [{ slug, from, rate, focus, ...more }] });
/** A phone alone: whole at the left, the caption beside it, and `detail` (x, y, width, height of its screen) again, larger. */
const ph = (slug: string, from: number, dur: number, caption: string, detail: Part, rate = 1): Shot => ({ dur, caption, items: [{ slug, from, rate, detail }], push: 0.025 });
const still = (slug: string, dur: number, caption: string, focus = 0, more: Partial<Item> = {}): Shot => ({ dur, caption, items: [{ slug, focus, ...more }], push: 0.03 });
const phStill = (slug: string, dur: number, caption: string, detail: Part): Shot => ({ dur, caption, items: [{ slug, detail }], push: 0.03 });
const HEADLINE = "Remote control for the agents\non your computer";
const endCard = (dur: number): Shot => ({ dur, say: "Free and open source", title: { headline: HEADLINE, lines: ["Free and open source"], mono: "vendetta.sh" } });
const askedPhone = marks(PHONE).asked;
const CARD: Part = [0, 0.42, 1, 0.26];
const question = (dur: number, caption: string): Shot => ph(PHONE, askedPhone - 1, dur, caption, CARD);
const approval = (caption: string, second: number): Shot[] => [ph("approval", 0.3, 3.2, caption, [0, 0.535, 1, 0.26]), ph("approval", 3.7, second, caption, [0, 0.5, 1, 0.26])];

const developers: Shot[] = [
  clip("chooser-jump", 1.0, 4.5, "The chooser lists every agent", 0),
  clip("chooser-jump", 5.5, 4, "Jump to the one that is asking", 0.55),
  still("screen-terminal-full", 3.5, "The overview sorts them by what they need"),
  question(6.5, "Away from the desk, its question arrives"),
  ...approval("Read the command, allow it once", 3.3),
  clip("change-diff", 2.2, 3.5, "Read the diff and mark a line", 0.45, 1.5),
  clip("change-diff", 7.45, 3.5, "Read the diff and mark a line", 1, 1.5),
  clip("marks-photo", 4.0, 6, "Box what looks wrong in a screenshot", 0.35, 1.4),
  ph("new-agent", 0.5, 3, "Start a new agent from the phone", [0, 0.04, 1, 0.2]),
  ph("new-agent", 3.6, 3, "Start a new agent from the phone", [0, 0.52, 1, 0.26]),
  clip("restore", 1.0, 3.2, "Enter reopens an ended conversation", 0),
  clip("restore", 4.2, 2.8, "Enter reopens an ended conversation", 0),
  clip("schedule-history", 2.0, 6, "A failed run pauses until you look", 0, 1.6),
  { dur: 4, caption: "At the desk, the answer is in its terminal", items: [{ slug: PANE, from: marks(PANE).answered - 1, side: true, detail: [0, 0.44, 1, 0.3] }] },
];

const tour: Shot[] = [
  { dur: 5, caption: "Answer your coding agents from your phone", layout: "beside", push: 0, items: [{ slug: PHONE, map: later(heroPhone, 1.5) }, { slug: CHOOSER, map: later(heroChooser, 1.5) }], vertical: [{ slug: CHOOSER, map: later(heroChooser, 1.5) }, { slug: PHONE, map: later(heroPhone, 1.5) }] },
  clip("tab-labels", 0.8, 6, "One is waiting in a tab you can't see", 1),
  { ...clip("chooser-jump", 1.0, 4.5, "The chooser lists every agent", 0), vertical: [{ slug: "chooser-compact", from: 0.5 }] },
  { ...clip("chooser-jump", 5.5, 4.5, "Jump to the one that is asking", 0.55), vertical: [{ slug: "chooser-compact", from: 5 }] },
  question(6, "Its question arrives as buttons"),
  ...approval("Approve a command from anywhere", 2.8),
  ph("voice-note", 1.4, 4.5, "Send a voice note", [0, 0.53, 1, 0.26]),
  ph("listen", 1.3, 1.8, "Hear the reply read aloud", [0, 0.38, 1, 0.26]),
  ph("listen", 3.3, 2.2, "Hear the reply read aloud", [0, 0.6, 1, 0.25]),
  ph("marks-video", 2.9, 5, "Box the frame that's wrong", [0, 0.24, 1, 0.26], 0.8),
  clip("team-tree", 2.5, 3.5, "A manager agent leads a team", 0.1),
  clip("team-tree", 6.0, 3.5, "A manager agent leads a team", 0.1),
  clip("webhook-run", 4.0, 5, "A webhook starts a run", 0, 1.4),
  ph("share-project", 2.2, 2.3, "Share a project with someone", [0, 0.08, 1, 0.25]),
  ph("share-project", 4.6, 4.2, "Share a project with someone", [0, 0.16, 1, 0.26]),
  phStill("beat-friends", 4, "Every message says who sent it", [0, 0.33, 1, 0.26]),
  { dur: 4, caption: "On every screen you own", push: 0.015, items: [{ slug: "screen-browser" }, { slug: "screen-iphone", from: 2.4 }] },
  { dur: 4, caption: "On every screen you own", push: 0.015, items: [{ slug: "still-chooser" }, { slug: "screen-desktop" }] },
  { dur: 8, caption: "One conversation on every screen", push: 0, items: one[0].items!.map((item) => ({ ...item, map: later(item.map!, 1.5) })) },
  endCard(6),
];

// The voice note, the working line, and the cue sheet stay on the web takes: the native voice note and
// working line are a developer's conversations, not Lena's cut, and the native cue sheet opens the menu but rewrites nothing.
const video: Shot[] = [
  ph("voice-note-web", 0.5, 3.5, "Ask for the cut in a voice note", [0, 0.73, 1, 0.26], 1.25),
  ph("voice-note-web", 4.875, 4.5, "Ask for the cut in a voice note", [0, 0.62, 1, 0.27], 1.25),
  ph("working-line-web", 2.0, 6, "See which step it is on", [0, 0.56, 1, 0.27]),
  ph("marks-video", 2.9, 5, "Box a frame and say what is wrong", [0, 0.24, 1, 0.26], 0.8),
  ph("marks-video", 6.95, 4, "Mark a stretch to cut", [0, 0.5, 1, 0.27]),
  ph("cue-sheet-web", 4.5, 2, "Rewrite a line of the narration", [0, 0.7, 1, 0.27], 1.2),
  ph("cue-sheet-web", 6.9, 3.2, "Rewrite a line of the narration", [0, 0.52, 1, 0.27], 1.2),
  ph("cue-sheet-web", 10.74, 2.8, "Rewrite a line of the narration", [0, 0.7, 1, 0.27], 1.2),
  clip("marks-audio", 3.0, 8, "Mark the loud moment on its waveform", 0.3, 1.4),
];

// Listen stays on the web take (it reads this report; the native one reads a developer's reply), and the pricing page has no native take.
const founders: Shot[] = [
  still("company-overview", 4.5, "One project, ten agents with roles", 0),
  clip("team-tree", 1.5, 4.5, "The chief of staff's team opens as a tree", 0.1),
  clip("team-tree", 6.0, 4.5, "A member's question opens from the tree", 0.1),
  phStill("beat-company", 3.5, "The same team on the phone", [0, 0.4, 1, 0.26]),
  clip("webhook-run", 2.5, 5, "A support ticket starts a triage run", 0.3),
  clip("webhook-run", 7.5, 4.5, "A new agent takes the ticket", 0),
  phStill("company-report", 4, "Monday's report arrives from the chief", [0, 0.35, 1, 0.26]),
  ph("listen-web", 4.6, 3.5, "Listen reads it aloud", [0, 0.66, 1, 0.25], 0.55),
  phStill("company-pricing-web", 4.5, "A lead answers with options on a page", [0, 0.2, 1, 0.27]),
  still("company-overview", 4, "A refund waits for the owner's answer", 0, { crop: [0, 0, 0.56, 0.7] }),
];

const friends: Shot[] = [
  still("still-settings-people-focus", 4.4, "Dessi adds Tom and Rui as people", 0),
  clip("container-project", 1.5, 4, "The project runs in a container", 0.2, 1.4),
  clip("container-project", 7.1, 4, "The project runs in a container", 0.2, 1.4),
  ph("share-project", 2.2, 2.4, "She shares it with each of them", [0, 0.08, 1, 0.25]),
  ph("share-project", 4.6, 4.2, "She shares it with each of them", [0, 0.16, 1, 0.26]),
  phStill("beat-friends", 4, "Every message says who sent it", [0, 0.33, 1, 0.26]),
  phStill("beat-friends", 4, "The agent answers each of them by name", [0, 0.5, 1, 0.26]),
  phStill("end-share", 3.5, "Only she can end a share", [0, 0.7, 1, 0.26]),
];

// Simple and Advanced stay on the web takes (the native ones are a developer's account, not this family's); the pinned list has no
// native take; and the family chat stays web because the native still shows a schedule prompting a shared container chat, which plan/gaps.md says fails.
const families: Shot[] = [
  phStill("add-person", 3.5, "Peter adds Ani as a person", [0, 0.13, 1, 0.26]),
  phStill("family-list", 3.5, "He shares the groceries project with her", [0, 0.33, 1, 0.26]),
  ph("simple-advanced-web", 0, 3.5, "Simple mode shows only the chats", [0, 0.02, 1, 0.26], 0.5),
  phStill("family-chat-web", 3.5, "Ani asks for olive oil in a voice note", [0, 0.38, 1, 0.24]),
  phStill("family-chat-web", 3.5, "The agent adds it and answers with the list", [0, 0.56, 1, 0.22]),
  ph("page-pinned-web", 0.5, 3, "The list is a page pinned in the chat", [0, 0.02, 1, 0.25], 0.6),
  ph("page-pinned-web", 2.6, 6, "Tick items as you shop", [0, 0.05, 1, 0.25]),
  ph("simple-advanced-web", 4.2, 3.5, "Advanced is one switch in Settings", [0, 0.05, 1, 0.25], 1.25),
  ph("simple-advanced-web", 8.6, 3, "It adds the overview and schedules", [0, 0.02, 1, 0.26], 1.25),
];

const film = (id: string, shots: Shot[], alt: string, posterAt: number, maxBytes = 10 * MB): Film => ({ id, width: 1920, height: 1080, shots, alt, posterAt, maxBytes });
const tall = (of: Film, shots = of.shots): Film => ({ ...of, id: `${of.id}-vertical`, width: 1080, height: 1920, shots });

const HERO: Film = {
  id: "hero", width: 1920, height: 1200, shots: hero, loop: true, posterAt: 8, maxBytes: 4 * MB,
  alt: "A terminal lists eight coding agents; one turns to a question mark. On the phone beside it the question arrives as a card with three options, Redis is tapped, and in the terminal the agent is working again",
};
const TOUR = film("tour", tour, "The tour of Vendetta in ninety seconds: an agent waits unseen in a terminal tab, the chooser finds it, its question and an approval are answered on a phone, then voice notes, marks on a video, a team of agents, a shared project, and one conversation on a terminal, a phone, and a browser", 3.5, 16 * MB);

export const films: Record<string, Film> = {
  hero: HERO,
  "one-conversation": {
    id: "one-conversation", width: 1920, height: 760, shots: one, loop: true, posterAt: 2, maxBytes: 3 * MB,
    alt: "One agent's question on three screens side by side: its terminal pane, a phone, and a browser. Redis is tapped on the phone, and the terminal and the browser show the answer and the agent working on",
  },
  "film-developers": film("film-developers", developers, "A developer's day with several agents: the chooser in the terminal, a question and an approval answered on a phone, a diff and a screenshot marked, a new agent started, an ended conversation reopened, and a failed scheduled run acknowledged", 14),
  tour: TOUR,
  "film-video": film("film-video", video, "Reviewing an agent's video from a phone: a voice note asks for the cut, the working line shows its step, a frame is boxed, a stretch is marked, a narration line is rewritten, and a sound is marked on its waveform", 17),
  "film-founders": film("film-founders", founders, "A small company's agents: the overview of a chief of staff, leads, and members, the team as a tree, a webhook starting a triage run, the weekly report read aloud, and a pricing choice on a page", 8),
  "film-friends": film("film-friends", friends, "Friends sharing one project: two people added in Settings, the project's container, the share sheet, and a chat where each message is under its sender's name", 25),
  "film-families": film("film-families", families, "A family's shopping list: a person added, Simple mode, a voice note asking for olive oil, and the list as a pinned page with items ticked", 22),
  "hero-vertical": tall(HERO, heroTall),
  "tour-vertical": tall(TOUR),
};
