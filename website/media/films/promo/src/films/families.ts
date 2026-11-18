// film-families: "The family's shopping list". Peter hosts, Ani joins, project groceries.
// Starts on the Shopping list chat with its pinned list and ends on it, with three more items ticked.
//
// Beats of plan/use-cases.md (Family) used, in order: Peter adds Ani as a person; he shares the
// groceries container project; her app is in Simple mode; Ani's voice note asks for olive oil and
// lemons; the agent answers with the list as a page pinned in the chat; items are ticked at the
// shop. "Advanced is one switch in Settings" follows Simple mode from the old cut. Left out: Ani
// pairing her phone and a second phone showing the ticks (no capture of either; the ticks are
// seen on one screen), the recipe photo from the share sheet and the Friday question on two lock
// screens (no captures), and the oven timer (its only capture is another world's chat).
import { cap, hold, pin, type SlabDef } from "../kit/captures";
import type { FilmDef } from "../kit/film";

const LIST = cap("page-pinned-web");
const MODE = cap("simple-advanced-web");
// The Shopping list chat in the web client at phone width: its header, the pinned list, and the list's rows.
const list: SlabDef = { cap: "page-pinned-web", frame: "browser", crop: { top: 0, h: 1500 } };

export const families: FilmDef = {
  slug: "film-families",
  alt: "A family's shopping list: the list pinned in a chat, Ani added as a person, the groceries project shared with her, Simple mode with only the chats, her voice note asking for olive oil and lemons and the agent's answer, olive oil and lemons ticked on the list, Advanced switched on in Settings, and the list again with four of eight left",
  poster: 43,
  shots: [
    // The list, with the title; a flight to the Add Person sheet.
    {
      kind: "fly",
      beats: [0, 16],
      enter: "arrive",
      exit: "whip",
      title: { say: { lines: ["The family's", "shopping list."], sub: ["Peter hosts.", "Ani joins."] }, beats: [0.5, 4.5] },
      land: [12],
      stations: [
        { slab: { ...list, at: hold(1) }, w: 660, tallW: 900, lift: 40, caption: { text: "One list for the Saturday shop", beats: [4.9, 9.4] } },
        { slab: { cap: "add-person", frame: "phone" }, w: 430, tallW: 640, lift: 40, caption: { text: "Peter adds Ani as a person", beats: [10.2, 15.6] } },
      ],
    },
    // What follows: the shared project on his phone, the app in Simple mode, her voice note and the agent's answer.
    {
      kind: "rail",
      beats: [16, 32],
      land: [16, 21, 26],
      heroes: [
        { slab: { cap: "family-list", frame: "phone" }, w: 500, tallW: 641, label: "He shares the groceries project with her" },
        { slab: { cap: "simple-advanced-web", frame: "page" }, w: 480, tallW: 620, from: 1, label: "Simple mode shows only the chats" },
        { slab: { cap: "family-chat-web", frame: "browser", crop: { top: 890, h: 800 } }, w: 1060, tallW: 1000, label: "Ani asks for olive oil in a voice note" },
      ],
    },
    // The list the agent answered with; the crash zoom lands on its rows on beat 40, and olive oil and lemons are ticked.
    {
      kind: "punch",
      beats: [32, 48],
      hit: 40,
      // The pointer waits outside the list until the close-up, and stops before the third tick: that one is the end's.
      slab: { ...list, at: (f, cue) => (f < cue.punch ? 2 : Math.min(5.2, 2.9 + (f - cue.punch) / 30)) },
      events: { oliveOil: 122, lemons: 166 },
      region: { x: 0, y: 0.112, w: 1, h: 0.25 },
      wide: { lines: ["The agent answers", "with the list"], sub: ["A page pinned", "in the chat"] },
      close: { lines: ["Tick items", "as you shop"] },
    },
    // The thinner bar and on: Settings, where Advanced is switched on, and the fuller app it gives.
    {
      kind: "fly",
      beats: [48, 58],
      enter: "whip",
      exit: "whip",
      land: [],
      stations: [
        {
          slab: { cap: "simple-advanced-web", frame: "page", at: pin(MODE.marks!.switched, "enter", { after: 22, rate: 1.15 }) },
          w: 415, tallW: 600, lift: 85,
          caption: { text: "Advanced is one switch in Settings", beats: [48.6, 57.6] },
        },
      ],
    },
    // The list again: eggs are ticked as the screen settles, four of eight left. Then the mark.
    {
      kind: "end",
      beats: [58, 72],
      enter: "whip",
      slab: { ...list, at: pin(LIST.marks!.eggs, "enter", { after: 24, min: 5.2 }) },
      w: 700, tallW: 880,
      mark: 64,
      caption: { text: "The list stays pinned in the chat", beats: [58.7, 62.4] },
      line: "Free and open source. Runs on your computer.",
    },
  ],
  // A tap for each tick.
  sfx: [
    { shot: 2, cue: "oliveOil", sound: "tap", volume: 0.6, what: "olive oil is ticked" },
    { shot: 2, cue: "lemons", sound: "tap", volume: 0.6, what: "lemons are ticked" },
    { shot: 4, cue: "enter", sound: "tap", volume: 0.6, offset: 24, what: "eggs are ticked" },
  ],
};
