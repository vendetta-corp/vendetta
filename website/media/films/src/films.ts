// Every film: which captures, in which order, for how long, under which caption.
// Clip moments come from the captures' own manifests (`marks`), so a re-capture moves them.
import manifest from "./sources.json";
import type { Film, Item, Shot, TimeMap } from "./shots";

const marks = (slug: string): Record<string, number> => (manifest as Record<string, { marks?: Record<string, number> }>)[slug]?.marks ?? {};
const MB = 1_000_000;

// MARK: The question, on three screens

const CHOOSER = "chooser-question";
const PHONE = "question-arrives-web";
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
  { dur: 7.5, items: [{ ...heroItems(5)[1], zoom: 1.35, focus: 0.04 }], push: 0.02, origin: [0.5, 0.45] },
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

const phoneShot = (slug: string, from: number, dur: number, caption: string, more: Partial<Item> = {}, rate = 1): Shot => ({ dur, caption, items: [{ slug, from, rate, ...more }] });
const clip = phoneShot;
/** A phone in a wide film: larger than the stage, its top or bottom past the edge, so its text reads. `focus` is the part kept (0 top, 1 bottom). Tall films show it whole. */
const ph = (slug: string, from: number, dur: number, caption: string, focus: number, rate = 1, zoom = 1.36): Shot => ({ dur, caption, items: [{ slug, from, rate, zoom, focus }] });
const phStill = (slug: string, dur: number, caption: string, focus: number, shot: Partial<Shot> = {}): Shot => still(slug, dur, caption, { zoom: 1.36, focus }, shot);
const still = (slug: string, dur: number, caption: string, more: Partial<Item> = {}, shot: Partial<Shot> = {}): Shot => ({ dur, caption, items: [{ slug, ...more }], push: 0.035, ...shot });
const HEADLINE = "Remote control for the agents\non your computer";
const endCard = (dur: number): Shot => ({ dur, say: "Free and open source", title: { headline: HEADLINE, lines: ["Free and open source"], mono: "vendetta.sh" } });
const askedPhone = marks(PHONE).asked;

const developers: Shot[] = [
  clip("chooser-jump", 1.0, 4.5, "The chooser lists every agent"),
  clip("chooser-jump", 5.5, 4, "Jump to the one that is asking"),
  still("screen-terminal-full", 3.5, "The overview sorts them by what they need"),
  ph(PHONE, askedPhone - 1, 6.5, "Away from the desk, its question arrives", 0.05),
  ph("approval", 1.5, 6.5, "Read the command, allow it once", 0.12),
  clip("change-diff", 2.2, 7, "Read the diff and mark a line", {}, 1.5),
  clip("marks-photo", 4.0, 6, "Box what looks wrong in a screenshot", {}, 1.4),
  ph("new-agent", 2.6, 6, "Start a new agent from the phone", 0, 1.6),
  clip("restore", 1.0, 6, "Enter reopens an ended conversation"),
  clip("schedule-history", 2.0, 6, "A failed run pauses until you look", {}, 1.6),
  clip(PANE, marks(PANE).answered - 1, 4, "At the desk, the answer is in its terminal"),
];

const tour: Shot[] = [
  { dur: 5, caption: "Answer your coding agents from your phone", layout: "desk", items: [{ slug: CHOOSER, map: later(heroChooser, 1.5) }, { slug: PHONE, map: later(heroPhone, 1.5) }] },
  clip("tab-labels", 0.8, 6, "One is waiting in a tab you can't see"),
  { ...clip("chooser-jump", 1.0, 4.5, "The chooser lists every agent"), vertical: [{ slug: "chooser-compact", from: 0.5 }] },
  { ...clip("chooser-jump", 5.5, 4.5, "Jump to the one that is asking"), vertical: [{ slug: "chooser-compact", from: 5 }] },
  ph(PHONE, askedPhone - 1, 6, "Its question arrives as buttons", 0.05),
  ph("approval", 1.5, 6, "Approve a command from anywhere", 0.12),
  ph("voice-note", 2.6, 4.5, "Send a voice note", 0.95, 1.8),
  ph("listen", 3.5, 4, "Hear the reply read aloud", 0.8, 1.3),
  ph("marks-video", 2.0, 5, "Box the frame that's wrong", 0.4, 1.3, 1.2),
  clip("team-tree", 2.5, 7, "A manager agent leads a team"),
  clip("webhook-run", 4.0, 5, "A webhook starts a run", {}, 1.4),
  ph("share-project", 2.5, 6.5, "Share a project with someone", 1, 1.3),
  phStill("friends-chat", 4, "Every message says who sent it", 0.5),
  still("screen-terminal", 2, "On every screen you own", {}, { push: 0.01 }),
  still("screen-browser", 2, "On every screen you own", {}, { push: 0.01 }),
  ph("page-pinned", 3, 2, "On every screen you own", 0),
  still("screen-desktop", 2, "On every screen you own", {}, { push: 0.01 }),
  { dur: 8, caption: "One conversation on every screen", push: 0, items: one[0].items!.map((item) => ({ ...item, map: later(item.map!, 1.5) })) },
  endCard(6),
];

const video: Shot[] = [
  ph("voice-note", 0.5, 8, "Ask for the cut in a voice note", 0.95, 1.25),
  ph("working-line", 2.0, 6, "See which step it is on", 0.75),
  ph("marks-video", 1.5, 7, "Box a frame and say what is wrong", 0.4, 1, 1.2),
  ph("marks-video", 8.8, 6, "Mark a stretch to cut", 0.4, 1, 1.2),
  ph("cue-sheet", 4.5, 8, "Rewrite a line of the narration", 0.85, 1.2, 1.2),
  clip("marks-audio", 3.0, 8, "Mark the loud moment on its waveform", {}, 1.4),
];

const founders: Shot[] = [
  still("company-overview", 5, "One project, ten agents with roles"),
  clip("team-tree", 1.5, 9, "The chief of staff's team opens as a tree"),
  clip("webhook-run", 2.5, 9.5, "A support ticket starts a triage run"),
  ph("listen", 1.5, 8.5, "Monday's report, read aloud", 0.6),
  phStill("company-pricing", 5, "A lead answers with options on a page", 0.35),
  still("company-overview", 4.5, "A refund waits for the owner's answer", { crop: [0, 0, 0.56, 0.62] }),
];

const friends: Shot[] = [
  still("still-settings-people-focus", 5, "Dessi adds Tom and Rui as people"),
  clip("container-project", 1.5, 8, "The project runs in a container", {}, 1.4),
  ph("share-project", 2.0, 5, "She shares it with each of them", 1),
  ph("share-project", 7.0, 5, "She shares it with each of them", 1),
  phStill("friends-chat", 4, "Every message says who sent it", 0.5),
  phStill("friends-chat", 4, "The agent answers each of them by name", 0.5, { cam: 1.035, push: 0.03 }),
];

const families: Shot[] = [
  phStill("family-people", 4.5, "Peter adds Ani as a person", 0),
  ph("simple-advanced", 0, 4, "Simple mode shows only the chats", 0, 0.5),
  phStill("family-chat", 6, "Ani asks for olive oil in a voice note", 0.2),
  ph("page-pinned", 0.5, 3.5, "The list is a page pinned in the chat", 0, 0.6),
  ph("page-pinned", 2.6, 6, "Tick items as you shop", 0),
  ph("simple-advanced", 4.2, 7, "Advanced adds the overview and schedules", 0.3, 1.25),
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
