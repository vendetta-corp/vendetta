// film-families: "The family's shopping list". Peter hosts, Ani joins, project groceries.
// Starts on the Shopping list chat with its pinned list and ends on it, with three more items ticked.
//
// Beats of plan/use-cases.md (Family) used, in order: Peter adds Ani from his terminal; the home's
// chats on his phone; Ani's voice note asks for olive oil and lemons; the agent answers with the
// list as a page pinned in the chat; items are ticked at the shop. Left out: Ani pairing her phone and a second phone showing the ticks (no capture of either; the ticks are
// seen on one screen), the recipe photo from the share sheet and the Friday question on two lock
// screens (no captures), and the oven timer (its only capture is another world's chat).
import { cap, hold, pin, type SlabDef } from "../kit/captures";
import type { FilmDef } from "../kit/film";

const LIST = cap("page-pinned-web");
// The Shopping list chat in the web client at phone width: its header, the pinned list, and the list's rows.
const list: SlabDef = { cap: "page-pinned-web", frame: "browser", crop: { top: 0, h: 1500 } };

export const families: FilmDef = {
  slug: "film-families",
  tone: "#f2b63c",
  alt: "A family's shopping list: the list pinned in a chat, Ani added with one terminal command, the home's chats on Peter's phone, her voice note asking for olive oil and lemons and the agent's answer, olive oil and lemons ticked on the list, and the list again with four of eight left",
  poster: 43,
  shots: [
    // The list, with the title; a flight to the terminal that adds Ani.
    {
      kind: "fly",
      beats: [0, 16],
      enter: "arrive",
      exit: "whip",
      title: { say: { lines: ["The family's", "shopping list."], sub: ["Peter hosts.", "Ani joins."] }, beats: [0.5, 4.5] },
      land: [12],
      stations: [
        { slab: { ...list, at: hold(1) }, w: 660, tallW: 900, lift: 40, caption: { text: "One list for the Saturday shop", beats: [4.9, 9.4] } },
        { slab: { cap: "people-add-family", frame: "terminal", label: "home", crop: { top: 0, h: 1640 } }, w: 900, tallW: 1000, lift: 40, caption: { text: "One command adds Ani", beats: [10.2, 15.6] } },
      ],
    },
    // What follows: the home's chats on his phone, her voice note and the agent's answer.
    {
      kind: "rail",
      beats: [16, 32],
      land: [16, 24],
      heroes: [
        { slab: { cap: "family-list", frame: "phone" }, w: 500, tallW: 641, label: "The home's chats on Peter's phone" },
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
    // The list again: eggs are ticked as the screen settles, four of eight left. Then the mark.
    {
      kind: "end",
      beats: [48, 64],
      enter: "whip",
      slab: { ...list, at: pin(LIST.marks!.eggs, "enter", { after: 24, min: 5.2 }) },
      w: 700, tallW: 880,
      mark: 56,
      caption: { text: "The list stays pinned in the chat", beats: [48.7, 54.4] },
      line: "Free and open source. Runs on your computer.",
    },
  ],
  // A tap for each tick.
  sfx: [
    { shot: 2, cue: "oliveOil", sound: "tap", volume: 0.6, what: "olive oil is ticked" },
    { shot: 2, cue: "lemons", sound: "tap", volume: 0.6, what: "lemons are ticked" },
    { shot: 3, cue: "enter", sound: "tap", volume: 0.6, offset: 24, what: "eggs are ticked" },
  ],
};
