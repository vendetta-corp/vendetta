// film-developers: "Run several agents and answer them from your phone". Mara, world `dev`.
// Starts on the terminal chooser and ends on it, with the agent that asked working again.
//
// Beats of plan/use-cases.md (Developer) used, in order: the chooser; an agent asks; the question
// arrives on the phone as buttons; an approval, Allow once; the diff with a marked line; back at
// the desk. "Start a new agent from the phone" stands in for the manager beat (its capture is a
// still). Left out for length: the overview (a still), the voice note and marks on video (the
// promo shows both), restore and the failed schedule (they are in the guide).
import { FPS, beatF } from "../kit/grid";
import { cap, pin, type SlabDef } from "../kit/captures";
import type { FilmDef } from "../kit/film";

const CHOOSER = cap("chooser-question");
const PANE = cap("agent-question");
const chooser: SlabDef = { cap: "chooser-question", frame: "terminal", label: "vendetta" };
const pane: SlabDef = { cap: "agent-question", frame: "terminal", label: "omp" };

export const developers: FilmDef = {
  slug: "film-developers",
  tone: "#3ecf8e",
  alt: "A developer's day with several agents: the chooser in a terminal lists them, one stops to ask a question, the question is answered on a phone, an approval is allowed, a line of a diff is marked and a new agent started there, and back at the desk the answer is in the agent's terminal and the chooser shows it working again",
  poster: 22,
  shots: [
    // The chooser, with the title; one agent turns to a question mark; a flight to its pane, where the question is.
    {
      kind: "fly",
      beats: [0, 16],
      enter: "arrive",
      exit: "whip",
      title: { say: { lines: ["Run several", "agents."], sub: ["Answer them", "from your phone."] }, beats: [0.5, 5] },
      land: [12],
      stations: [
        { slab: { ...chooser, at: pin(CHOOSER.marks!.asked, "enter", { after: beatF(8.4) }) }, w: 1100, tallW: 1400, tallAim: -0.09, tallPan: 0.03, caption: { text: "The chooser lists every agent", beats: [5.4, 8.3] } },
        {
          // The question prints as the camera comes in.
          slab: { ...pane, crop: { top: 290, h: 1470 }, tallCrop: { top: 0, h: 1860 }, at: pin(PANE.marks!.asked, "land1", { after: -8 }) },
          w: 1000, tallW: 1160, lift: 50,
          caption: { text: "One of them stops to ask a question", beats: [8.7, 15.6] },
        },
      ],
    },
    // The phone brakes in from the pan; the question card arrives; the crash zoom lands on its options on beat 24; Redis is tapped.
    {
      kind: "punch",
      beats: [16, 32],
      enter: "whip",
      hit: 24,
      // The native capture is three states: working, the question card, answered. Each is held until its moment.
      slab: { cap: "question-arrives", frame: "phone", at: (f, cue) => (f < cue.arrives ? 1 : f < cue.tap + 2 ? 4 : 6.95 + (f - cue.tap - 2) / FPS) },
      events: { arrives: 38 },
      region: { x: 0, y: 0.44, w: 1, h: 0.37 },
      tap: { x: 0.196, y: 0.556, after: 46 },
      wide: { lines: ["Away from the desk,", "its question arrives"] },
      close: { lines: ["Tap an answer"], sub: ["The agent works on"] },
    },
    // Three more things done from there: an approval, a mark on a diff, a new agent.
    {
      kind: "rail",
      beats: [32, 50],
      land: [32, 38, 44],
      heroes: [
        { slab: { cap: "approval", frame: "phone" }, w: 500, tallW: 641, from: 2.6, label: "Read the command, allow it once" },
        { slab: { cap: "change-diff", frame: "browser" }, w: 1120, tallW: 1040, from: 4.3, rate: 1.5, label: "Read the diff and mark a line" },
        { slab: { cap: "new-agent", frame: "phone" }, w: 500, tallW: 641, from: 3.1, label: "Start a new agent from the phone" },
      ],
    },
    // Back at the desk: the pane takes the answer as the full mix returns (beat 52).
    {
      kind: "fly",
      beats: [50, 58],
      enter: "whip",
      exit: "whip",
      land: [],
      stations: [
        {
          slab: { ...pane, crop: { top: 520, h: 1320 }, tallCrop: { top: 0, h: 1860 }, at: pin(PANE.marks!.answered, "enter", { after: beatF(52) - beatF(50) }) },
          w: 1060, tallW: 1160, lift: 60,
          caption: { text: "At the desk, the answer is in its terminal", beats: [50.6, 57.6] },
        },
      ],
    },
    // The chooser again: the agent that asked is working. Then the mark.
    {
      kind: "end",
      beats: [58, 72],
      enter: "whip",
      slab: { ...chooser, at: pin(CHOOSER.marks!.answered, "enter", { after: 24 }) },
      w: 1150, tallW: 1000,
      mark: 64,
      caption: { text: "In the chooser it is working again", beats: [58.7, 62.4] },
      line: "Free and open source. Runs on your computer.",
    },
  ],
  // The phone buzzes as the question reaches it.
  sfx: [{ shot: 1, cue: "arrives", sound: "buzz", volume: 0.55, what: "the question reaches the phone" }],
};
